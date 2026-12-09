//! Java reference cases for differences between the layered algorithm and ELK Java `0.12.2`
//! that are not covered by the model corpus.
//!
//! Each case is a pair of files in `tests/layered_java_parity`: `<name>.input.json` and, where
//! ELK Java lays the graph out, `<name>.expected.json` with the output of unmodified ELK Java
//! `0.12.2`. `references.json` in the same directory records the Java result of every case,
//! which is the exception for the graphs that ELK Java does not lay out. Seven cases with ports
//! of a root graph without a size (`ZERO_SIZE_RESIZE_CASES` of `java/check_reference.py`) are
//! the exception: unmodified ELK Java writes `NaN` for the y of those ports, and their expected
//! files hold the finite result of the corrected reference (`UPSTREAM_ISSUES.md`).
//!
//! The cases cover:
//!
//! 1. Post-compaction of a graph with a self loop from a port to the same port (Java fails).
//! 2. `NETWORK_SIMPLEX` node placement of a node with ports of self loops.
//! 3. The default aspect ratio of graph wrapping and of the rows of connected components.
//! 4. Junction points of edges that post-compaction moves.
//! 5. An edge that ends at a port that is excluded from layout.
//! 6. An edge between two ports of the root graph.
//! 7. An inside self loop between two ports on a side across the layout direction (Java
//!    fails).
//! 8. Several cuts of multi-edge graph wrapping.
//! 9. The last vertical segment of an edge in post-compaction.
//! 10. Compaction of connected components.
//! 11. An edge that is reversed at a port that merges edges (`mergeEdges`, `hypernode`): the
//!     layout used to block.
//! 12. An edge without a port that ends at a node with fixed port sides: the end point of the
//!     edge's first section in the input says on which side the new port is.
//! 13. `NETWORK_SIMPLEX` node placement of a node with flexible port positions and the port of
//!     a self loop on a side along the layout direction (Java fails).
//! 14. A hierarchical port with a fixed side across the layout direction and `POLYLINE` or
//!     `SPLINES` edge routing (Java fails), and the graphs next to it that Java lays out.
//! 15. The centre label of an edge with post-compaction `LEFT`.
//! 16. A spline segment that several edges share, with post-compaction.
//! 17. The order in which the edges of a graph with `INCLUDE_CHILDREN` are imported: the
//!     edges of a level come before the edges of the levels below it.
//! 18. An edge between two children of a compound node that is excluded from layout, with
//!     `INCLUDE_CHILDREN` (Java fails), and the graphs next to it that Java lays out.
//! 19. A self loop between two ports without a side on a node with fixed port sides (Java
//!     fails), and the graphs next to it that Java lays out.
//! 20. The long edge dummy of a port on the side against the layout direction: it merges
//!     with the long edge dummy of an edge with a label, and its head labels keep their edge.
//! 21. Post-compaction of a graph with a vertical segment of negative height, which Java lays
//!     out (the check of case 1 must not reject it).
//! 22. The order of the ports of a node with `considerModelOrder.strategy`: Java sorts them
//!     with `Collections.sort` and a comparator that answers "less" for both orders of two
//!     ports it cannot tell apart.
//! 23. The dummy node of a hierarchical port that is not in a layer when the sweep direction
//!     of the crossing minimization is chosen (Java fails).
//! 24. Crossing minimization with `considerModelOrder.strategy` after the first try, which
//!     keeps the initial order: Java declares the flag of the second try with the id of the
//!     flag of the first try, so the second try starts from a random order like the later ones.
//! 25. The first layer of a randomized sweep with `crossingMinimization.forceNodeModelOrder`:
//!     nodes with a model order keep their order.
//! 26. Ports on the north and south side of a node with fixed port sides and
//!     `considerModelOrder.strategy`: `NorthSouthPortPreprocessor` leaves the port list as it
//!     is and builds its own order for the dummy nodes of the ports.
//! 27. A node with fixed port sides and ports on the side against the edge flow, which get
//!     in-layer edges: the barycenter calculation visits the ports of a node in their
//!     current order, which the port distributor changes during the sweeps.
//! 28. `nodePlacement.strategy: NETWORK_SIMPLEX` and a port position that is not an integer:
//!     Java rounds with `Math.round`, which rounds `-4.5` to `-4`.
//! 29. `crossingMinimization.forceNodeModelOrder` and two nodes with the same
//!     `considerModelOrder.groupModelOrder.crossingMinimizationId`: Java compares the two
//!     `Integer` objects, which are the same object only for an id from -128 to 127.
//! 30. An edge with two sources or two targets (Java fails: the flat import with the
//!     message of `ElkGraphUtil.getSourceNode`, the import with `INCLUDE_CHILDREN` with
//!     `Hyperedges are not supported.`).
//! 31. The label of a self loop at a port of a node with fixed port positions.
//! 32. `BKNodePlacer`: Java adds the position of a node and the anchor of a port to a sum one
//!     after the other. With the other order a coordinate differs in its last digits, and a
//!     junction point of two edges that meet there is missing.
//! 33. A port with incoming and outgoing edges on a node with free port sides. The crossing
//!     counter reads a position for the port that it did not write: the value that an
//!     earlier count left in the array, which all counters of a graph share. Java fails in
//!     `BinaryIndexedTree` where that value is outside the tree (also with
//!     `INCLUDE_CHILDREN`), and lays the other graphs out with the order that the stale
//!     values give.
//! 34. The greedy switch of such a graph: the two in-layer counters of every pair of layers
//!     share one array of positions, and `GreedyPortDistributor` swaps two ports of a node
//!     and leaves the others where they are. The layout of one case used to block.
//! 35. `nodePlacement.strategy: LINEAR_SEGMENTS` after `crossingMinimization.strategy: NONE`,
//!     which does not number the layers: Java reads the index of a layer from the list of
//!     layers.
//! 36. `greedySwitch.type: ONE_SIDED` after a crossing minimization that kept the initial
//!     order of `considerModelOrder.strategy`: the flag of the first try stays on the graph,
//!     and the greedy switch keeps the order too.
//! 37. A hierarchical edge at a compound node with `portConstraints: FIXED_RATIO` and
//!     `INCLUDE_CHILDREN` (Java fails: the dummy node of the port gets no node size).
//! 38. Node promotion (`layering.nodePromotion.strategy`) with each strategy of Java
//!     `NodePromotion`. The model order strategies used to block on two graphs. Java fails
//!     with `NoSuchElementException` where the model order strategies read the first incoming
//!     or outgoing edge of a node without one, and in `BinaryIndexedTree` where the greedy
//!     switch counts the crossings of an in-layer edge that the promotion creates.
//! 39. `SortByInputModelProcessor` at a node with an in-layer edge (the layout used to block),
//!     and the order of the nodes in a layer of `COFFMAN_GRAHAM`, also with
//!     `coffmanGraham.layerBound`.
//! 40. The `DF_MODEL_ORDER` and `BF_MODEL_ORDER` layerers: a label dummy node without an
//!     incoming edge (Java fails with `NoSuchElementException`), and an edge against the
//!     model order, where the message names the nodes like Java.
//! 41. `STRETCH_WIDTH` with partitions whose edges form a cycle (Java runs out of memory, the
//!     layout used to block).
//! 42. A node with `FIRST_SEPARATE` whose edge leads to a node without a layer when the model
//!     order node comparator runs (Java fails with a `NullPointerException`).
//! 43. `BKNodePlacer` with fixed port sides: a junction point that depends on the order of
//!     the additions.
//! 44. An external port on the north or south side with incoming and outgoing edges in
//!     interactive layout (Java fails with the message of `InteractiveExternalPortPositioner`).
//! 45. A cycle that the cycle breaker leaves: the longest path, longest path source and
//!     Coffman-Graham layerers reach a node again (Java fails with `StackOverflowError`).
//! 46. The messages of the layer constraint processors, which name the node like Java.
//! 47. Option values of the option sweep: `alignment: CENTER`, `edgeRouting: UNDEFINED`,
//!     `portConstraints: FIXED_RATIO` with port labels, a self loop label with
//!     `portAlignment.north: CENTER`, `linearSegments.deflectionDampening`, the cycle breaker
//!     `SCC_NODE_TYPE`, and graph wrapping with `correctionFactor: 0` and
//!     `validify.strategy: LOOK_BACK`.
//! 48. `MEDIAN_LAYER_SWEEP` with `INCLUDE_CHILDREN`, and `SINGLE_EDGE` wrapping with
//!     `additionalEdgeSpacing` (Java fails in both).
//! 49. Option values in strings, parsed like Java: `elk.padding` with an empty entry or a
//!     control character before or after the text (Java `String.trim`), a `double` with a
//!     type suffix or in hexadecimal (`Double.parseDouble`), an enumeration value in lower
//!     case (Java takes the exact name and then the ordinal, also in other Unicode digits),
//!     and an enumeration set in lower case or with a control character after a comma.
//! 50. `portConstraints: FIXED_RATIO` with the node size given by the ports, by the minimum
//!     size or fixed: Java keeps the ratio of the input position of each port.
//! 51. Option values outside the bounds of the option: Java's layout engine does not check
//!     the bounds, so the algorithm runs with the value (a negative `deflectionDampening`,
//!     `thoroughness: 0`, negative spacings, an aspect ratio of 0 for graph wrapping, a
//!     negative layer id, edge priority or high degree node threshold).
//! 52. `NETWORK_SIMPLEX` node placement of a graph with many long edges between nodes with
//!     fixed port sides: many pivots, each of which elk-rs makes with the bookkeeping of
//!     Graphviz (`incremental_pivots.rs`) and must make the same as Java (elk-rs#6).
//! 53. `elk.hierarchyHandling` `INCLUDE_CHILDREN` as the ordinal `1`, and under the key
//!     `elk.hierarchyHandling` in a graph that `layout_json` lays out on its DOM path: the
//!     adjustments of the JSON output must read the option like the option setter.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout;
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::RecursiveGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{BasicProgressMonitor, Maybe};
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::layout_api::layout_json;
use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::ElkGraphJson;

const EPSILON: f64 = 1e-6;

/// A layout of these small graphs takes milliseconds.
const LAYOUT_TIMEOUT: Duration = Duration::from_secs(30);

/// The cases that ELK Java lays out.
const LAYOUT_CASES: &[&str] = &[
    "network_simplex_port_self_loop",
    "wrapping_multi_edge_default_aspect_ratio",
    "wrapping_default_aspect_ratio_without_ports",
    "wrapping_single_edge_default_aspect_ratio",
    "wrapping_multi_edge_three_cuts",
    "wrapping_multi_edge_three_cuts_down",
    "component_row_width_float",
    "post_compaction_edge_length_junction_point",
    "post_compaction_edge_length_junction_points_left",
    "post_compaction_last_vertical_segment",
    "post_compaction_last_vertical_segment_down",
    "port_without_layout_edge",
    "port_without_layout_edge_include_children",
    "port_without_layout_edges_fixed_order",
    "port_without_layout_edge_in_nested_graph",
    "root_port_edge",
    "root_port_edge_reversed",
    "root_port_edge_down",
    "root_port_edge_sized_root",
    "root_port_edge_include_children",
    "components_compaction_group_locks",
    "components_compaction_group_locks_with_edge",
    "components_compaction_group_locks_nested",
    "inside_self_loop_two_ports_along_direction",
    "merge_edges_reversed_edge",
    "merge_edges_layer_constraint_first",
    "merge_edges_layer_constraint_last",
    "hypernode_reversed_edge",
    "merge_edges_external_port",
    "edge_section_end_point_target_north",
    "edge_section_end_point_source_south",
    "edge_section_end_point_fixed_position",
    "edge_section_end_point_in_nested_graph",
    "edge_section_end_point_to_descendant",
    "edge_section_end_point_from_descendant",
    "edge_section_end_point_port_without_layout",
    "edge_section_end_point_two_sections",
    "hierarchical_port_across_direction_polyline_single_edge",
    "hierarchical_port_across_direction_orthogonal",
    "hierarchical_port_across_direction_splines_free_ports",
    "hierarchical_port_along_direction_splines",
    "post_compaction_left_center_label",
    "post_compaction_splines_shared_segment",
    "include_children_compound_self_loop_edge_order",
    "include_children_compound_end_point_edge_order",
    "include_children_no_layout_compound_without_edge",
    "include_children_no_layout_compound_edge_without_layout",
    "self_loop_ports_with_side_fixed_side",
    "self_loop_ports_without_side_free",
    "inverted_port_long_edge_dummy_merge",
    "inverted_port_head_labels_east",
    "post_compaction_negative_height_segment",
    "model_order_parallel_edges",
    "include_children_model_order_merge_edges",
    "model_order_crossings_after_first_try",
    "force_node_model_order_first_layer",
    "model_order_south_ports_without_edges",
    "model_order_north_south_ports_with_edges",
    "fixed_side_port_against_flow_in_layer_edges",
    "model_order_fixed_side_port_against_flow",
    "network_simplex_fixed_pos_port_negative_half",
    "force_node_model_order_group_id_outside_integer_cache",
    "force_node_model_order_group_id_inside_integer_cache",
    "fixed_pos_self_loop_label",
    "bk_node_placer_junction_point",
    "free_port_both_directions",
    "free_port_both_directions_node_order",
    "greedy_switch_free_port_both_directions",
    "crossing_minimization_none_free_port_both_directions",
    "crossing_minimization_none_fixed_order_south_port",
    "linear_segments_parallel_edges_without_crossing_minimization",
    "linear_segments_fixed_side_port_without_crossing_minimization",
    "linear_segments_unconnected_node_without_crossing_minimization",
    "one_sided_greedy_switch_model_order",
    "node_promotion_nikolov",
    "node_promotion_nikolov_pixel",
    "node_promotion_nikolov_improved_pixel",
    "node_promotion_dummy_node_percentage",
    "node_promotion_node_count_percentage_include_children",
    "node_promotion_model_order_left_to_right_port",
    "node_promotion_model_order_right_to_left_two_nodes",
    "node_promotion_model_order_right_to_left",
    "node_promotion_float_order",
    "sort_by_input_model_in_layer_edge",
    "coffman_graham_in_layer_order",
    "coffman_graham_layer_bound",
    "bk_node_placer_junction_point_fixed_side",
    "alignment_center_float",
    "edge_routing_undefined",
    "edge_routing_undefined_include_children",
    "fixed_ratio_port_labels",
    "self_loop_label_north_port_alignment_center",
    "linear_segments_deflection_dampening",
    "linear_segments_deflection_dampening_far_junction_point",
    "scc_node_type_cycle_breaker",
    "wrapping_correction_factor_zero",
    "wrapping_look_back",
    "model_order_enforced_group_crossing_count",
    "model_order_enforced_group_force_node_model_order",
    "model_order_enforced_group_include_children",
    "fixed_ratio_port_compound_without_size",
    "root_ports_without_edges_fixed_side",
    "root_ports_without_edges_fixed_side_include_children",
    "root_ports_without_edges_east_and_north",
    "option_parse_padding_empty_entry",
    "option_parse_padding_trailing_control_character",
    "option_parse_padding_leading_control_character",
    "option_parse_double_type_suffix",
    "option_parse_double_hexadecimal",
    "option_parse_enum_lower_case",
    "option_parse_enum_unicode_digit",
    "option_parse_enum_set_lower_case",
    "option_parse_enum_set_control_character",
    "fixed_ratio_node_size_ports",
    "fixed_ratio_node_size_minimum",
    "fixed_ratio_fixed_node_size",
    "fixed_ratio_wide_node",
    "out_of_range_deflection_dampening",
    "out_of_range_thoroughness",
    "out_of_range_node_node_spacing",
    "out_of_range_spacing_base_value",
    "out_of_range_wrapping_aspect_ratio",
    "out_of_range_layer_id",
    "out_of_range_edge_priority",
    "out_of_range_high_degree_node_threshold",
    "network_simplex_placement_long_edges",
    "hierarchy_handling_ordinal",
    "hierarchy_handling_short_key_dom_path",
];

/// The cases that ELK Java does not lay out, with a part of the error that the layout must
/// report. The first two errors, `UNDEFINED_PORT_SIDE_ERROR`, `NOT_SIMPLE_EDGE_ERROR` and
/// `INTERACTIVE_EXTERNAL_PORT_ERROR` have the message of the Java exception.
const ERROR_CASES: &[(&str, &str)] = &[
    (
        "post_compaction_port_self_loop",
        "Invalid hitboxes for scanline constraint calculation.",
    ),
    (
        "network_simplex_flexible_node_port_self_loop",
        "NEdge must have a source and target NNode specified.",
    ),
    (
        "inside_self_loop_two_ports_across_direction",
        "org.eclipse.elk.core.UnsupportedGraphException: A graph has a layer without nodes",
    ),
    (
        "network_simplex_flexible_node_port_position",
        "org.eclipse.elk.core.UnsupportedGraphException: The network simplex node placement has \
         no position for a port of a node with flexible port positions.",
    ),
    (
        "hierarchical_port_across_direction_polyline",
        GREEDY_SWITCH_PORT_ERROR,
    ),
    (
        "hierarchical_port_across_direction_polyline_down",
        GREEDY_SWITCH_PORT_ERROR,
    ),
    (
        "hierarchical_port_across_direction_splines",
        SPLINE_PORT_ERROR,
    ),
    (
        "hierarchical_port_across_direction_splines_down",
        SPLINE_PORT_ERROR,
    ),
    (
        "include_children_no_layout_compound_edge",
        "org.eclipse.elk.core.UnsupportedGraphException: The source or the target of edge \
         ElkEdge \"e\" ElkNode \"x\" (0.0,0.0 | 30.0,30.0) -> ElkNode \"y\" (0.0,0.0 | 30.0,30.0) \
         could not be found.",
    ),
    (
        "self_loop_ports_without_side_fixed_side",
        UNDEFINED_PORT_SIDE_ERROR,
    ),
    (
        "self_loop_ports_without_side_fixed_side_right",
        UNDEFINED_PORT_SIDE_ERROR,
    ),
    (
        "hierarchical_port_dummy_without_layer",
        "org.eclipse.elk.core.UnsupportedGraphException: A node that is not in a layer of its \
         graph is reached when the sweep direction of the crossing minimization is chosen.",
    ),
    ("hyperedge_two_sources", NOT_SIMPLE_EDGE_ERROR),
    ("hyperedge_two_targets", NOT_SIMPLE_EDGE_ERROR),
    (
        "include_children_hyperedge_two_sources",
        "org.eclipse.elk.core.UnsupportedGraphException: Hyperedges are not supported.",
    ),
    (
        "free_port_both_directions_crossing_counter",
        CROSSING_COUNTER_PORT_ERROR,
    ),
    (
        "include_children_free_port_both_directions",
        CROSSING_COUNTER_PORT_ERROR,
    ),
    (
        "include_children_nested_free_port_both_directions",
        CROSSING_COUNTER_PORT_ERROR,
    ),
    (
        "include_children_fixed_ratio_compound",
        "org.eclipse.elk.core.UnsupportedGraphException: An edge that crosses the border of a \
         node with children is not supported when the node has the port constraints FIXED_RATIO",
    ),
    (
        "node_promotion_model_order_left_to_right_no_incoming_edge",
        NODE_PROMOTION_EDGE_ERROR,
    ),
    (
        "node_promotion_model_order_right_to_left_no_outgoing_edge",
        NODE_PROMOTION_EDGE_ERROR,
    ),
    (
        "node_promotion_in_layer_edge_crossing_counter",
        CROSSING_COUNTER_PORT_ERROR,
    ),
    (
        "df_model_order_layerer_label_dummy",
        "org.eclipse.elk.core.UnsupportedGraphException: The DF model order layer assigner \
         found a label dummy node without an incoming edge.",
    ),
    (
        "bf_model_order_layerer_label_dummy",
        "org.eclipse.elk.core.UnsupportedGraphException: The BF model order layer assigner \
         found a label dummy node without an incoming edge.",
    ),
    (
        "df_model_order_layerer_edge_against_model_order",
        "org.eclipse.elk.core.UnsupportedGraphException: The DF model order layer assigner \
         placed the edge from n_root.n5 to n_root.n0 in the same or an earlier layer.",
    ),
    (
        "bf_model_order_layerer_edge_against_model_order",
        "org.eclipse.elk.core.UnsupportedGraphException: The BF model order layer assigner \
         placed the edge from n_root.c to n_root.n5 in the same or an earlier layer.",
    ),
    (
        "stretch_width_layerer_partition_cycle",
        "org.eclipse.elk.core.UnsupportedGraphException: The stretch width layerer cannot place \
         the remaining nodes because their constraints form a cycle.",
    ),
    (
        "min_width_layerer_partition_cycle",
        "org.eclipse.elk.core.UnsupportedGraphException: The min width layerer cannot place the \
         remaining nodes because their edges form a cycle.",
    ),
    (
        "interactive_layerer_partition_cycle",
        "org.eclipse.elk.core.UnsupportedGraphException: The interactive layerer cannot place the \
         nodes because their edges form a cycle.",
    ),
    (
        "model_order_node_comparator_first_separate_node",
        "org.eclipse.elk.core.UnsupportedGraphException: An edge of a node with the layer \
         constraint FIRST_SEPARATE or LAST_SEPARATE leads to a node that was not placed in a \
         layer.",
    ),
    (
        "interactive_external_port_north_both_directions",
        INTERACTIVE_EXTERNAL_PORT_ERROR,
    ),
    (
        "interactive_external_port_south_both_directions",
        INTERACTIVE_EXTERNAL_PORT_ERROR,
    ),
    (
        "longest_path_layerer_cycle",
        "org.eclipse.elk.core.UnsupportedGraphException: The longest path layerer found a cycle",
    ),
    (
        "longest_path_source_layerer_cycle",
        "org.eclipse.elk.core.UnsupportedGraphException: The longest path source layerer found \
         a cycle",
    ),
    (
        "coffman_graham_layerer_cycle",
        "org.eclipse.elk.core.UnsupportedGraphException: The Coffman-Graham layerer found a \
         cycle",
    ),
    (
        "layer_constraint_last_separate_outgoing_edge",
        "org.eclipse.elk.core.UnsupportedConfigurationException: Node 'root.n0' has its layer \
         constraint set to LAST_SEPARATE",
    ),
    (
        "layer_constraint_last_outgoing_edge",
        "org.eclipse.elk.core.UnsupportedConfigurationException: Node 'root.n11' has its layer \
         constraint set to LAST",
    ),
    (
        "median_layer_sweep_include_children",
        "org.eclipse.elk.core.UnsupportedGraphException: The median heuristic found a node \
         without a weight.",
    ),
    (
        "single_edge_wrapping_long_edge_joiner",
        "org.eclipse.elk.core.UnsupportedGraphException: A long edge dummy node has more \
         incoming than outgoing edges.",
    ),
    ("root_port_connected_to_child", ROOT_EXTERNAL_PORT_ERROR),
    (
        "root_port_connected_to_child_include_children",
        ROOT_EXTERNAL_PORT_ERROR,
    ),
    ("root_port_inside_label", ROOT_EXTERNAL_PORT_ERROR),
    (
        "json_import_edge_without_source",
        "org.eclipse.elk.graph.json.JsonImportException: An edge must have at least one source \
         and one target (edge id: 'h').",
    ),
    (
        "json_import_primitive_edge_without_source",
        "org.eclipse.elk.graph.json.JsonImportException: Id must be a string or an integer: \
         'null'.",
    ),
    (
        "json_import_primitive_edge_port_of_another_node",
        "org.eclipse.elk.graph.json.JsonImportException: The source port of an edge must be a \
         port of the edge's source node (edge id: 'h').",
    ),
    (
        "json_import_missing_incoming_section",
        "org.eclipse.elk.graph.json.JsonImportException: Referenced edge section does not \
         exist: zz (edge id: 'h').",
    ),
];

/// The error where ELK Java fails with `NullPointerException` in
/// `ElkGraphImporter.transformExternalPort` for an external port of the root graph.
const ROOT_EXTERNAL_PORT_ERROR: &str =
    "org.eclipse.elk.core.UnsupportedGraphException: The root graph has an external port";

/// The error where ELK Java fails with `NoSuchElementException` in the model order node
/// promotion.
const NODE_PROMOTION_EDGE_ERROR: &str =
    "org.eclipse.elk.core.UnsupportedGraphException: The model order node promotion needs an \
     edge that a node does not have.";

/// The message of the Java `IllegalStateException` in `InteractiveExternalPortPositioner`.
const INTERACTIVE_EXTERNAL_PORT_ERROR: &str =
    "Interactive layout does not support NORTH/SOUTH ports with incoming _and_ outgoing edges.";

/// The error where ELK Java fails in `BinaryIndexedTree` with an index outside the tree.
const CROSSING_COUNTER_PORT_ERROR: &str =
    "org.eclipse.elk.core.UnsupportedGraphException: The crossing counter has no position for \
     the port at the other end of an edge.";

/// The message of the Java `IllegalArgumentException` in `ElkGraphUtil.getSourceNode`.
const NOT_SIMPLE_EDGE_ERROR: &str = "Passed edge is not 'simple'.";

/// The message of the Java `IllegalArgumentException` in `SelfLoopType.fromPortSides`.
const UNDEFINED_PORT_SIDE_ERROR: &str = "Port sides must not contain UNDEFINED";

/// The error where ELK Java fails in `AdjacencyList.addAdjacencyOf` of the greedy switch
/// crossing counter.
const GREEDY_SWITCH_PORT_ERROR: &str =
    "org.eclipse.elk.core.UnsupportedGraphException: The greedy switch crossing counter has no \
     position for the port at the other end of an edge. The port is not on the facing side of \
     a node in the neighbouring layer.";

/// The error where ELK Java fails in `SplineSegment.anchorY`.
const SPLINE_PORT_ERROR: &str =
    "org.eclipse.elk.core.UnsupportedGraphException: The spline edge router has no y coordinate \
     for a port on the north or south side of its node.";

fn fixture_directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/layered_java_parity")
}

fn read_fixture(file_name: &str) -> String {
    let path = fixture_directory().join(file_name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// Runs `job` on its own thread, so that a layout that blocks fails the test instead of
/// stopping the whole test run.
fn run_with_timeout<T: Send + 'static>(label: &str, job: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(job());
    });
    match receiver.recv_timeout(LAYOUT_TIMEOUT) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => {
            panic!("{label}: the layout did not finish within {LAYOUT_TIMEOUT:?}")
        }
        Err(RecvTimeoutError::Disconnected) => panic!("{label}: the layout panicked"),
    }
}

fn layout_via_dom(input: &str) -> Value {
    let input = input.to_owned();
    run_with_timeout("dom", move || {
        initialize_plain_java_layout();
        let shared = Rc::new(RefCell::new(
            serde_json::from_str::<Value>(&input).expect("valid input json"),
        ));
        let mut importer = Maybe::default();
        let root = ElkGraphJson::for_graph_shared(shared.clone())
            .remember_importer(&mut importer)
            .to_elk()
            .unwrap();

        let mut engine = RecursiveGraphLayoutEngine::new();
        engine.layout(&root, &mut BasicProgressMonitor::new());

        importer
            .get_mut()
            .expect("importer")
            .transfer_layout(&root)
            .unwrap();

        let computed = shared.borrow().clone();
        computed
    })
}

fn try_layout_via_api(input: &str) -> Result<Value, String> {
    let input = input.to_owned();
    run_with_timeout("layout_json", move || {
        initialize_plain_java_layout();
        layout_json(&input, "{}").map(|out| serde_json::from_str(&out).expect("valid output json"))
    })
}

/// The geometry of a laid-out graph: the position and size of every node, port and label
/// and the route and junction points of every edge. A key is the path of identifiers from
/// the root to the element, followed by the name of the value.
type Geometry = BTreeMap<String, Vec<f64>>;

/// A number of the layout; `null` is a value that is not finite (NaN here).
fn number(value: &Value) -> f64 {
    if value.is_null() {
        f64::NAN
    } else {
        value.as_f64().expect("a number")
    }
}

fn point(value: &Value, target: &mut Vec<f64>) {
    target.push(number(&value["x"]));
    target.push(number(&value["y"]));
}

fn collect_geometry(element: &Value, path: &str, geometry: &mut Geometry) {
    for key in ["x", "y", "width", "height"] {
        if let Some(value) = element
            .get(key)
            .filter(|value| value.is_number() || value.is_null())
        {
            geometry.insert(format!("{path}/{key}"), vec![number(value)]);
        }
    }

    if element.get("sources").is_some() {
        // An edge. One that is not routed has no `sections` member at all.
        if let Some(sections) = element.get("sections").and_then(Value::as_array) {
            geometry.insert(format!("{path}/sections"), vec![sections.len() as f64]);
            for (index, section) in sections.iter().enumerate() {
                let mut points = Vec::new();
                point(&section["startPoint"], &mut points);
                if let Some(bend_points) = section.get("bendPoints").and_then(Value::as_array) {
                    bend_points
                        .iter()
                        .for_each(|bend_point| point(bend_point, &mut points));
                }
                point(&section["endPoint"], &mut points);
                geometry.insert(format!("{path}/section:{index}"), points);
            }
        }
        let junction_points = element
            .get("junctionPoints")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        if !junction_points.is_empty() {
            let mut points = Vec::new();
            junction_points
                .iter()
                .for_each(|junction_point| point(junction_point, &mut points));
            geometry.insert(format!("{path}/junctionPoints"), points);
        }
    }

    for list in ["children", "ports", "labels", "edges"] {
        let Some(elements) = element.get(list).and_then(Value::as_array) else {
            continue;
        };
        for (index, child) in elements.iter().enumerate() {
            let id = child
                .get("id")
                .and_then(Value::as_str)
                .map_or_else(|| index.to_string(), str::to_owned);
            collect_geometry(child, &format!("{path}/{list}:{id}"), geometry);
        }
    }
}

fn geometry_of(graph: &Value) -> Geometry {
    let mut geometry = Geometry::new();
    collect_geometry(graph, "", &mut geometry);
    geometry
}

fn assert_same_geometry(expected: &Value, actual: &Value, label: &str) {
    let expected = geometry_of(expected);
    let actual = geometry_of(actual);

    let expected_keys: Vec<_> = expected.keys().collect();
    let actual_keys: Vec<_> = actual.keys().collect();
    assert_eq!(expected_keys, actual_keys, "{label}: different elements");

    for (key, expected_values) in &expected {
        let actual_values = &actual[key];
        assert_eq!(
            expected_values.len(),
            actual_values.len(),
            "{label} {key}: expected {expected_values:?}, got {actual_values:?}"
        );
        for (expected_value, actual_value) in expected_values.iter().zip(actual_values) {
            assert!(
                (expected_value - actual_value).abs() <= EPSILON
                    || (expected_value.is_nan() && actual_value.is_nan()),
                "{label} {key}: expected {expected_values:?}, got {actual_values:?}"
            );
        }
    }
}

/// Lays the case out through the DOM importer and through `layout_json` and compares both
/// results with the output of ELK Java.
fn check_layout_case(name: &str) {
    let input = read_fixture(&format!("{name}.input.json"));
    let expected: Value =
        serde_json::from_str(&read_fixture(&format!("{name}.expected.json"))).unwrap();

    assert_same_geometry(&expected, &layout_via_dom(&input), &format!("{name} (dom)"));
    let api = try_layout_via_api(&input).unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_same_geometry(&expected, &api, &format!("{name} (layout_json)"));
}

fn java_results() -> Value {
    serde_json::from_str(&read_fixture("references.json")).unwrap()
}

macro_rules! java_layout_cases {
    ($($name:ident),* $(,)?) => { $(
        #[test]
        fn $name() {
            assert!(LAYOUT_CASES.contains(&stringify!($name)));
            check_layout_case(stringify!($name));
        }
    )* };
}

java_layout_cases!(
    network_simplex_port_self_loop,
    wrapping_multi_edge_default_aspect_ratio,
    wrapping_default_aspect_ratio_without_ports,
    wrapping_single_edge_default_aspect_ratio,
    wrapping_multi_edge_three_cuts,
    wrapping_multi_edge_three_cuts_down,
    component_row_width_float,
    post_compaction_edge_length_junction_point,
    post_compaction_edge_length_junction_points_left,
    post_compaction_last_vertical_segment,
    post_compaction_last_vertical_segment_down,
    port_without_layout_edge,
    port_without_layout_edge_include_children,
    port_without_layout_edges_fixed_order,
    port_without_layout_edge_in_nested_graph,
    root_port_edge,
    root_port_edge_reversed,
    root_port_edge_down,
    root_port_edge_sized_root,
    root_port_edge_include_children,
    components_compaction_group_locks,
    components_compaction_group_locks_with_edge,
    components_compaction_group_locks_nested,
    inside_self_loop_two_ports_along_direction,
    merge_edges_reversed_edge,
    merge_edges_layer_constraint_first,
    merge_edges_layer_constraint_last,
    hypernode_reversed_edge,
    merge_edges_external_port,
    edge_section_end_point_target_north,
    edge_section_end_point_source_south,
    edge_section_end_point_fixed_position,
    edge_section_end_point_in_nested_graph,
    edge_section_end_point_to_descendant,
    edge_section_end_point_from_descendant,
    edge_section_end_point_port_without_layout,
    edge_section_end_point_two_sections,
    hierarchical_port_across_direction_polyline_single_edge,
    hierarchical_port_across_direction_orthogonal,
    hierarchical_port_across_direction_splines_free_ports,
    hierarchical_port_along_direction_splines,
    post_compaction_left_center_label,
    post_compaction_splines_shared_segment,
    include_children_compound_self_loop_edge_order,
    include_children_compound_end_point_edge_order,
    include_children_no_layout_compound_without_edge,
    include_children_no_layout_compound_edge_without_layout,
    self_loop_ports_with_side_fixed_side,
    self_loop_ports_without_side_free,
    inverted_port_long_edge_dummy_merge,
    inverted_port_head_labels_east,
    post_compaction_negative_height_segment,
    model_order_parallel_edges,
    include_children_model_order_merge_edges,
    model_order_crossings_after_first_try,
    force_node_model_order_first_layer,
    model_order_south_ports_without_edges,
    model_order_north_south_ports_with_edges,
    fixed_side_port_against_flow_in_layer_edges,
    model_order_fixed_side_port_against_flow,
    network_simplex_fixed_pos_port_negative_half,
    force_node_model_order_group_id_outside_integer_cache,
    force_node_model_order_group_id_inside_integer_cache,
    fixed_pos_self_loop_label,
    bk_node_placer_junction_point,
    free_port_both_directions,
    free_port_both_directions_node_order,
    greedy_switch_free_port_both_directions,
    crossing_minimization_none_free_port_both_directions,
    crossing_minimization_none_fixed_order_south_port,
    linear_segments_parallel_edges_without_crossing_minimization,
    linear_segments_fixed_side_port_without_crossing_minimization,
    linear_segments_unconnected_node_without_crossing_minimization,
    one_sided_greedy_switch_model_order,
    node_promotion_nikolov,
    node_promotion_nikolov_pixel,
    node_promotion_nikolov_improved_pixel,
    node_promotion_dummy_node_percentage,
    node_promotion_node_count_percentage_include_children,
    node_promotion_model_order_left_to_right_port,
    node_promotion_model_order_right_to_left_two_nodes,
    node_promotion_model_order_right_to_left,
    node_promotion_float_order,
    sort_by_input_model_in_layer_edge,
    coffman_graham_in_layer_order,
    coffman_graham_layer_bound,
    bk_node_placer_junction_point_fixed_side,
    alignment_center_float,
    edge_routing_undefined,
    edge_routing_undefined_include_children,
    fixed_ratio_port_labels,
    self_loop_label_north_port_alignment_center,
    linear_segments_deflection_dampening,
    linear_segments_deflection_dampening_far_junction_point,
    scc_node_type_cycle_breaker,
    wrapping_correction_factor_zero,
    wrapping_look_back,
    model_order_enforced_group_crossing_count,
    model_order_enforced_group_force_node_model_order,
    model_order_enforced_group_include_children,
    fixed_ratio_port_compound_without_size,
    root_ports_without_edges_fixed_side,
    root_ports_without_edges_fixed_side_include_children,
    root_ports_without_edges_east_and_north,
    option_parse_padding_empty_entry,
    option_parse_padding_trailing_control_character,
    option_parse_padding_leading_control_character,
    option_parse_double_type_suffix,
    option_parse_double_hexadecimal,
    option_parse_enum_lower_case,
    option_parse_enum_unicode_digit,
    option_parse_enum_set_lower_case,
    option_parse_enum_set_control_character,
    fixed_ratio_node_size_ports,
    fixed_ratio_node_size_minimum,
    fixed_ratio_fixed_node_size,
    fixed_ratio_wide_node,
    out_of_range_deflection_dampening,
    out_of_range_thoroughness,
    out_of_range_node_node_spacing,
    out_of_range_spacing_base_value,
    out_of_range_wrapping_aspect_ratio,
    out_of_range_layer_id,
    out_of_range_edge_priority,
    out_of_range_high_degree_node_threshold,
    network_simplex_placement_long_edges,
    hierarchy_handling_ordinal,
    hierarchy_handling_short_key_dom_path,
);

#[test]
fn graphs_that_java_does_not_lay_out_are_rejected() {
    let results = java_results();
    for (name, expected_error) in ERROR_CASES {
        let input = read_fixture(&format!("{name}.input.json"));
        let error = match try_layout_via_api(&input) {
            Ok(_) => panic!("{name}: expected an error, ELK Java fails for this graph"),
            Err(error) => error,
        };
        assert!(
            error.starts_with("org.eclipse.elk.core.")
                || error.starts_with("org.eclipse.elk.graph.json."),
            "{name}: {error}"
        );
        assert!(error.contains(expected_error), "{name}: {error}");

        // The Java result of the case is an exception, not a layout.
        let java = results["results"][name]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: missing in references.json"));
        assert!(
            java.starts_with("java.lang.")
                || java.starts_with("java.util.")
                || java.starts_with("org.eclipse.elk.core.")
                || java.starts_with("org.eclipse.elk.graph.json."),
            "{name}: {java}"
        );
    }
}

#[test]
fn edge_in_a_compound_node_without_layout_fails_like_java() {
    // The compound node is excluded from layout, the edge between its children is not. Java
    // transforms the edge and does not find its end points.
    let name = "include_children_no_layout_compound_edge";
    let results = java_results();
    let java = results["results"][name].as_str().unwrap();
    assert!(
        java.starts_with(
            "org.eclipse.elk.core.UnsupportedGraphException: The source or the target of edge"
        ),
        "{java}"
    );
    let error = try_layout_via_api(&read_fixture(&format!("{name}.input.json")))
        .expect_err("expected an error");
    assert!(
        error.starts_with("org.eclipse.elk.core.UnsupportedGraphException: "),
        "{error}"
    );
}

#[test]
fn hierarchical_port_across_direction_fails_where_java_fails() {
    // ELK Java fails with a NullPointerException at two places. The message of the Java
    // exception names the value that is missing: the position of a port in the crossing
    // counter (`Integer`), or the y coordinate of a port in the spline router (`Double`).
    let results = java_results();
    for (name, java_value, expected_error) in [
        (
            "hierarchical_port_across_direction_polyline",
            "java.lang.Integer.intValue()",
            GREEDY_SWITCH_PORT_ERROR,
        ),
        (
            "hierarchical_port_across_direction_polyline_down",
            "java.lang.Integer.intValue()",
            GREEDY_SWITCH_PORT_ERROR,
        ),
        (
            "hierarchical_port_across_direction_splines",
            "java.lang.Double.doubleValue()",
            SPLINE_PORT_ERROR,
        ),
        (
            "hierarchical_port_across_direction_splines_down",
            "java.lang.Double.doubleValue()",
            SPLINE_PORT_ERROR,
        ),
    ] {
        let java = results["results"][name].as_str().unwrap();
        assert!(
            java.starts_with("java.lang.NullPointerException: ") && java.contains(java_value),
            "{name}: {java}"
        );
        let error = try_layout_via_api(&read_fixture(&format!("{name}.input.json")))
            .expect_err("expected an error");
        assert_eq!(error, expected_error, "{name}");
    }
}

#[test]
fn errors_of_internal_java_failures_keep_the_java_message() {
    let results = java_results();
    for (name, java_exception) in [
        (
            "post_compaction_port_self_loop",
            "java.lang.IllegalStateException: ",
        ),
        (
            "network_simplex_flexible_node_port_self_loop",
            "java.lang.IllegalStateException: ",
        ),
        (
            "self_loop_ports_without_side_fixed_side",
            "java.lang.IllegalArgumentException: ",
        ),
        (
            "self_loop_ports_without_side_fixed_side_right",
            "java.lang.IllegalArgumentException: ",
        ),
        (
            "hyperedge_two_sources",
            "java.lang.IllegalArgumentException: ",
        ),
        (
            "hyperedge_two_targets",
            "java.lang.IllegalArgumentException: ",
        ),
        (
            "interactive_external_port_north_both_directions",
            "java.lang.IllegalStateException: ",
        ),
        (
            "interactive_external_port_south_both_directions",
            "java.lang.IllegalStateException: ",
        ),
    ] {
        let java = results["results"][name].as_str().unwrap();
        let message = java
            .strip_prefix(java_exception)
            .unwrap_or_else(|| panic!("{name}: {java}"));
        let error = try_layout_via_api(&read_fixture(&format!("{name}.input.json")))
            .expect_err("expected an error");
        assert_eq!(
            error,
            format!("org.eclipse.elk.core.UnsupportedConfigurationException: {message}"),
            "{name}"
        );
    }
}

#[test]
fn elk_exceptions_of_java_have_the_same_message() {
    // Where ELK Java throws one of its own exceptions, the layout reports the same exception
    // with the same message, including the names of the nodes and edges in it. This includes
    // the `JsonImportException` of the JSON importer, which elkjs reports with the same text.
    let results = java_results();
    let mut checked = 0;
    for (name, _) in ERROR_CASES {
        let java = results["results"][name].as_str().unwrap();
        if !java.starts_with("org.eclipse.elk.") {
            continue;
        }
        let error = try_layout_via_api(&read_fixture(&format!("{name}.input.json")))
            .expect_err("expected an error");
        assert_eq!(error, java, "{name}");
        checked += 1;
    }
    assert_eq!(checked, 10);
}

#[test]
fn root_port_edge_sets_the_side_of_the_source_port() {
    // The edge makes `rp` an output of the root graph: it goes to the side that the layout
    // direction points to and moves with the border of the root graph. `rq` stays.
    let input = read_fixture("root_port_edge.input.json");
    for (label, out) in [
        ("dom", layout_via_dom(&input)),
        (
            "layout_json",
            try_layout_via_api(&input).expect("layout_json"),
        ),
    ] {
        let port = |id: &str| {
            out["ports"]
                .as_array()
                .unwrap()
                .iter()
                .find(|port| port["id"] == id)
                .unwrap_or_else(|| panic!("{label}: missing {id}"))
        };
        assert_eq!(out["width"].as_f64(), Some(84.0), "{label} width");
        assert_eq!(port("rp")["x"].as_f64(), Some(84.0), "{label} rp x");
        assert_eq!(port("rq")["x"].as_f64(), Some(0.0), "{label} rq x");
        assert!(
            out["edges"][0].get("sections").is_none(),
            "{label}: the edge between the root ports is not routed"
        );
    }
}

#[test]
fn stretch_width_layering_of_a_node_without_height_fails() {
    // ELK Java does not end for this graph, so it is not a fixture with a Java result. The node
    // `z` has no height, which makes the normalized size of `n` infinite. Java resets the
    // layering and widens the layers forever; Rust reports that no width can place the nodes.
    let input = r#"{
        "id": "root",
        "layoutOptions": {
            "elk.algorithm": "layered",
            "elk.layered.layering.strategy": "STRETCH_WIDTH"
        },
        "children": [
            { "id": "z", "width": 30, "height": 0 },
            { "id": "n", "width": 30, "height": 30 }
        ],
        "edges": [{ "id": "e", "sources": ["z"], "targets": ["n"] }]
    }"#;
    let error = try_layout_via_api(input).expect_err("expected an error");
    assert!(
        error.starts_with("org.eclipse.elk.core.UnsupportedGraphException: The stretch width layerer cannot place the remaining nodes with any layer width."),
        "{error}"
    );

    // A node without height and without edges does not stretch a layer; Java lays this out.
    let input = input.replace(
        r#"[{ "id": "e", "sources": ["z"], "targets": ["n"] }]"#,
        "[]",
    );
    try_layout_via_api(&input).expect("a layout");
}

#[test]
fn node_promotion_with_an_unplaced_label_dummy_fails() {
    // ELK Java does not end for this graph either. `BF_MODEL_ORDER` leaves the label dummy of
    // the edge against the model order without a layer. In Java the dummy stays connected and
    // keeps the id of its target, so `NodePromotion` promotes the target by one layer in every
    // iteration and never stops; Rust drops the dummy and reports the edge without an end.
    let input = r#"{
        "id": "root",
        "layoutOptions": {
            "elk.algorithm": "layered",
            "elk.layered.layering.strategy": "BF_MODEL_ORDER",
            "elk.layered.cycleBreaking.strategy": "GREEDY",
            "elk.direction": "DOWN",
            "elk.layered.layering.nodePromotion.strategy": "NIKOLOV_PIXEL"
        },
        "children": [
            { "id": "n0", "width": 39, "height": 38 },
            { "id": "n1", "width": 43, "height": 30 }
        ],
        "edges": [{
            "id": "e3", "sources": ["n1"], "targets": ["n0"],
            "labels": [{
                "id": "e3l", "text": "x", "width": 15, "height": 10,
                "layoutOptions": { "elk.edgeLabels.placement": "CENTER" }
            }]
        }]
    }"#;
    let error = try_layout_via_api(input).expect_err("expected an error");
    assert_eq!(
        error,
        "org.eclipse.elk.core.UnsupportedGraphException: The node promotion found an edge \
         without a source or a target node."
    );
}

#[test]
fn every_fixture_is_a_test_case() {
    let results = java_results();
    assert_eq!(results["java"], "unmodified ELK v0.12.2");

    let mut fixtures: Vec<String> = std::fs::read_dir(fixture_directory())
        .unwrap()
        .filter_map(|entry| {
            let file_name = entry.unwrap().file_name().into_string().unwrap();
            file_name.strip_suffix(".input.json").map(str::to_owned)
        })
        .collect();
    fixtures.sort();

    let mut cases: Vec<String> = LAYOUT_CASES
        .iter()
        .copied()
        .chain(ERROR_CASES.iter().map(|(name, _)| *name))
        .map(str::to_owned)
        .collect();
    cases.sort();
    assert_eq!(fixtures, cases);

    for name in LAYOUT_CASES {
        assert_eq!(results["results"][name], "layout", "{name}");
        assert!(
            fixture_directory()
                .join(format!("{name}.expected.json"))
                .exists(),
            "{name}: missing expected output"
        );
    }
    assert_eq!(
        results["results"].as_object().unwrap().len(),
        cases.len(),
        "references.json lists other cases"
    );
}
