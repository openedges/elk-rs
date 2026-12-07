use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use rustc_hash::{FxHashMap, FxHashSet};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

use org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::nodespacing::NodeLabelAndSizeCalculator;
use org_eclipse_elk_core::org::eclipse::elk::core::math::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::options::direction::Direction;
use org_eclipse_elk_core::org::eclipse::elk::core::options::edge_label_placement::EdgeLabelPlacement;
use org_eclipse_elk_core::org::eclipse::elk::core::options::hierarchy_handling::HierarchyHandling;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_label_placement::PortLabelPlacement;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::options::size_constraint::SizeConstraint;
use org_eclipse_elk_core::org::eclipse::elk::core::unsupported_configuration::UnsupportedConfigurationException;
use org_eclipse_elk_core::org::eclipse::elk::core::util::adapters::{
    ElkGraphAdapters, PortAdapter,
};
use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::java_double_to_string;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{ElkUtil, EnumSet};
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::MapPropertyHolder;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{
    ElkConnectableShapeRef, ElkEdgeRef, ElkGraphElement, ElkGraphElementRef, ElkLabelRef,
    ElkNodeRef, ElkPortRef, ElkShape,
};

use crate::org::eclipse::elk::alg::layered::components::ComponentOrderingStrategy;
use crate::org::eclipse::elk::alg::layered::graph::transform::elk_graph_transformer::OriginStore;
use crate::org::eclipse::elk::alg::layered::graph::{
    LEdge, LGraph, LGraphRef, LGraphUtil, LLabel, LLabelRef, LNode, LNodeRef, LPort, LPortRef,
};
use crate::org::eclipse::elk::alg::layered::options::{
    CrossingMinimizationStrategy, CycleBreakingStrategy, GraphProperties, GroupOrderStrategy,
    InternalProperties, LayeredOptions, LayeredSpacings, LayeringStrategy, NodePromotionStrategy,
    OrderingStrategy, Origin, OriginId, PortType,
};

pub struct ElkGraphImporter<'a> {
    origin_store: &'a mut OriginStore,
    node_map: FxHashMap<OriginId, LNodeRef>,
    port_map: FxHashMap<OriginId, LPortRef>,
    label_map: FxHashMap<OriginId, LLabelRef>,
    top_level_elkgraph: Option<ElkNodeRef>,
    top_level_lgraph: Option<LGraphRef>,
}

impl<'a> ElkGraphImporter<'a> {
    pub fn new(origin_store: &'a mut OriginStore) -> Self {
        ElkGraphImporter {
            origin_store,
            node_map: FxHashMap::default(),
            port_map: FxHashMap::default(),
            label_map: FxHashMap::default(),
            top_level_elkgraph: None,
            top_level_lgraph: None,
        }
    }

    pub fn import_graph(&mut self, elkgraph: &ElkNodeRef) -> LGraphRef {
        let lgraph = self.create_lgraph(elkgraph);
        self.top_level_elkgraph = Some(elkgraph.clone());
        self.top_level_lgraph = Some(lgraph.clone());

        if self
            .graph_property(elkgraph, CoreOptions::PARTITIONING_ACTIVATE)
            .unwrap_or(false)
        {
            {
                let mut graph_guard = lgraph.lock();
                let mut graph_properties = graph_guard
                    .get_property(InternalProperties::GRAPH_PROPERTIES)
                    .unwrap_or_else(EnumSet::none_of);
                graph_properties.insert(GraphProperties::Partitions);
                graph_guard
                    .set_property(InternalProperties::GRAPH_PROPERTIES, Some(graph_properties));
            }
        }

        let ports: Vec<ElkPortRef> = {
            let mut graph_mut = elkgraph.borrow_mut();
            graph_mut.ports().iter().cloned().collect()
        };
        for port in &ports {
            self.ensure_defined_port_side(&lgraph, port);
        }

        let has_external_ports = {
            let mut graph_guard = lgraph.lock();
            let mut graph_properties = graph_guard
                .get_property(InternalProperties::GRAPH_PROPERTIES)
                .unwrap_or_else(EnumSet::none_of);
            self.check_external_ports(elkgraph, &mut graph_properties);
            let has_external_ports = graph_properties.contains(&GraphProperties::ExternalPorts);
            graph_guard.set_property(InternalProperties::GRAPH_PROPERTIES, Some(graph_properties));
            has_external_ports
        };
        if has_external_ports {
            for port in &ports {
                self.transform_external_port(elkgraph, &lgraph, port);
            }
        }

        if self.should_calculate_minimum_graph_size(elkgraph) {
            self.calculate_minimum_graph_size(elkgraph, &lgraph);
        }

        // Apply a spacing configuration based on a base value (if it has been requested).
        // The computed spacing values are set on the LGraph and not on the ElkGraph, so that
        // a second layout run with a different base value is not affected by the first one.
        Self::apply_spacing_base_value(&lgraph);

        let hierarchy_handling = self
            .graph_property(elkgraph, LayeredOptions::HIERARCHY_HANDLING)
            .unwrap_or(HierarchyHandling::Inherit);

        if hierarchy_handling == HierarchyHandling::IncludeChildren {
            self.import_hierarchical_graph(elkgraph, &lgraph);
        } else {
            self.import_flat_graph(elkgraph, &lgraph);
        }

        if ElkTrace::global().compound_width {
            {
                let graph_guard = lgraph.lock();
                let node_count = graph_guard.layerless_nodes().len();
                let edge_count: usize = graph_guard.layerless_nodes().iter().map(|n| {
                    let ng = n.lock();
                    ng.ports().iter().map(|p| {
                        let pg = p.lock();
                        pg.outgoing_edges().len()
                    }).sum::<usize>()
                }).sum();
                let graph_id = elkgraph.borrow_mut().connectable().shape().graph_element()
                    .identifier().unwrap_or("<no-id>").to_owned();
                eprintln!("[compound-width] after_import: graph={} nodes={} edges={}", graph_id, node_count, edge_count);
            }
        }

        lgraph
    }

    /// Mirrors Java `LayeredSpacings.withBaseValue(...).apply(lgraph)`, which is only
    /// invoked when `SPACING_BASE_VALUE` has been set explicitly. Spacing options that
    /// were set explicitly are not overwritten.
    fn apply_spacing_base_value(lgraph: &LGraphRef) {
        let base_value = lgraph
            .lock()
            .get_property(LayeredOptions::SPACING_BASE_VALUE);
        if let Some(base_value) = base_value {
            LayeredSpacings::with_base_value(base_value).apply(lgraph);
        }
    }

    fn import_hierarchical_graph(&mut self, elkgraph: &ElkNodeRef, lgraph: &LGraphRef) {
        // Java importHierarchicalGraph: first the nodes of every level of the layout run, then
        // the edges of every level.
        self.import_hierarchical_nodes(elkgraph, lgraph);
        self.import_hierarchical_edges(elkgraph, lgraph);
    }

    /// Transforms the nodes of every level of the layout run (the first loop of Java
    /// importHierarchicalGraph): the children of `elkgraph` and, level by level, the children
    /// of every child that gets a nested graph.
    fn import_hierarchical_nodes(&mut self, elkgraph: &ElkNodeRef, lgraph: &LGraphRef) {
        let parent_graph_direction = LGraphUtil::get_direction(lgraph);
        // Java counts the nodes of all levels with one model order index, in the order of
        // its queue, and sets the two graph properties at the end on the top-level graph
        // only.
        let mut model_order_index = 0i32;
        let mut cb_group_model_orders: FxHashSet<i32> = FxHashSet::default();

        // A graph node whose children are to be transformed, and the graph they are added to.
        let mut elk_graph_queue: VecDeque<(ElkNodeRef, LGraphRef)> = VecDeque::new();
        elk_graph_queue.push_back((elkgraph.clone(), lgraph.clone()));
        while let Some((elk_parent, parent_lgraph)) = elk_graph_queue.pop_front() {
            self.import_hierarchical_children(
                &elk_parent,
                &parent_lgraph,
                parent_graph_direction,
                &mut model_order_index,
                &mut cb_group_model_orders,
                &mut elk_graph_queue,
            );
        }

        let mut graph_guard = lgraph.lock();
        graph_guard.set_property(
            InternalProperties::MAX_MODEL_ORDER_NODES,
            Some(model_order_index),
        );
        graph_guard.set_property(
            InternalProperties::CB_NUM_MODEL_ORDER_GROUPS,
            Some(cb_group_model_orders.len() as i32),
        );
    }

    /// Transforms the children of `elkgraph` into `lgraph` and queues every child that gets a
    /// nested graph.
    fn import_hierarchical_children(
        &mut self,
        elkgraph: &ElkNodeRef,
        lgraph: &LGraphRef,
        parent_graph_direction: Direction,
        model_order_index: &mut i32,
        cb_group_model_orders: &mut FxHashSet<i32>,
        elk_graph_queue: &mut VecDeque<(ElkNodeRef, LGraphRef)>,
    ) {
        let parent_needs_model_order = self.needs_model_order_based_on_parent(elkgraph);

        let children: Vec<ElkNodeRef> = {
            let mut graph_mut = elkgraph.borrow_mut();
            graph_mut.children().iter().cloned().collect()
        };
        self.node_map.reserve(children.len());

        for child in children {
            // Java assigns the model order before it checks whether the node is laid out, so
            // an excluded node takes an index as well.
            let child_needs_model_order = parent_needs_model_order
                && !self
                    .graph_property(&child, LayeredOptions::CONSIDER_MODEL_ORDER_NO_MODEL_ORDER)
                    .unwrap_or(false);
            if child_needs_model_order {
                self.set_element_model_order_for_node(&child, *model_order_index);
                *model_order_index += 1;
                if self.has_graph_property(&child, LayeredOptions::GROUP_MODEL_ORDER_CYCLE_BREAKING_ID) {
                    if let Some(group_id) = self
                        .graph_property(&child, LayeredOptions::GROUP_MODEL_ORDER_CYCLE_BREAKING_ID)
                    {
                        cb_group_model_orders.insert(group_id);
                    }
                }
            }

            if self.should_skip_node(&child) {
                continue;
            }

            let has_children = {
                let mut child_ref = child.borrow_mut();
                !child_ref.children().is_empty()
            };
            let has_inside_self_loops = self.has_inside_self_loop_edge(&child);

            let mut nested_graph: Option<LGraphRef> = None;
            if (has_children || has_inside_self_loops)
                && self.is_part_of_hierarchical_layout_run(&child)
            {
                let created_nested = self.create_lgraph(&child);
                {
                    let mut nested_guard = created_nested.lock();
                    nested_guard
                        .set_property(LayeredOptions::DIRECTION, Some(parent_graph_direction));
                }
                // Apply a spacing configuration, for details see `import_graph`.
                Self::apply_spacing_base_value(&created_nested);
                if self.should_calculate_minimum_graph_size(&child) {
                    let child_ports: Vec<ElkPortRef> = {
                        let mut child_mut = child.borrow_mut();
                        child_mut.ports().iter().cloned().collect()
                    };
                    for port in &child_ports {
                        self.ensure_defined_port_side(&created_nested, port);
                    }
                    self.calculate_minimum_graph_size(&child, &created_nested);
                }
                nested_graph = Some(created_nested);
            }

            let Some(lnode) = self.transform_node(
                &child,
                lgraph,
                parent_graph_direction,
                child_needs_model_order,
            ) else {
                continue;
            };

            if let Some(nested_graph) = nested_graph {
                {
                    let mut nested_guard = nested_graph.lock();
                    nested_guard.set_parent_node(Some(lnode.clone()));
                }
                {
                    let mut node_guard = lnode.lock();
                    node_guard.set_nested_graph(Some(nested_graph.clone()));
                    node_guard.set_property(InternalProperties::COMPOUND_NODE, Some(true));
                }
                self.ensure_no_model_order_strategies(&lnode, &nested_graph);
                elk_graph_queue.push_back((child, nested_graph));
            }
        }
    }

    /// Whether a child of a graph with `INCLUDE_CHILDREN` is laid out in the same layout run:
    /// it uses ELK Layered and has hierarchy handling enabled.
    fn is_part_of_hierarchical_layout_run(&self, child: &ElkNodeRef) -> bool {
        let child_hierarchy_handling = self
            .graph_property(child, LayeredOptions::HIERARCHY_HANDLING)
            .unwrap_or(HierarchyHandling::Inherit);
        // Java resolves child INHERIT against the parent's INCLUDE_CHILDREN mode before the
        // import. The hierarchical import only runs under INCLUDE_CHILDREN, so INHERIT counts
        // as enabled here.
        let has_hierarchy_handling_enabled = matches!(
            child_hierarchy_handling,
            HierarchyHandling::IncludeChildren | HierarchyHandling::Inherit
        );
        has_hierarchy_handling_enabled
            && self
                .graph_property(child, CoreOptions::ALGORITHM)
                .map(|algorithm_id: String| {
                    LayeredOptions::ALGORITHM_ID.ends_with(algorithm_id.trim())
                })
                .unwrap_or(true)
    }

    /// Transforms the edges of `elkgraph` and of every level below it that is part of the
    /// same layout run (the second loop of Java importHierarchicalGraph).
    ///
    /// The levels are visited breadth first: the edges that `elkgraph` contains come first,
    /// then those of its children, and so on. The order is visible in the layout, because an
    /// edge without a port gets a new port on its node. A child counts even if it is excluded
    /// from layout or has no graph of its own: an edge that it contains and whose end points
    /// are not excluded is transformed, and fails if an end point was not transformed.
    fn import_hierarchical_edges(&mut self, elkgraph: &ElkNodeRef, lgraph: &LGraphRef) {
        // Java reads the model order condition of the top-level graph for every edge and
        // counts the edges of all levels with one index.
        let needs_model_order = self.needs_model_order_based_on_parent(elkgraph);
        let mut edge_model_order_index = 0i32;

        let mut elk_graph_queue: VecDeque<ElkNodeRef> = VecDeque::new();
        elk_graph_queue.push_back(elkgraph.clone());
        while let Some(elk_graph_node) = elk_graph_queue.pop_front() {
            self.import_contained_edges(
                &elk_graph_node,
                lgraph,
                needs_model_order,
                &mut edge_model_order_index,
                true,
            );

            let children: Vec<ElkNodeRef> = {
                let mut graph_mut = elk_graph_node.borrow_mut();
                graph_mut.children().iter().cloned().collect()
            };
            for child in children {
                if self.is_part_of_hierarchical_layout_run(&child) {
                    elk_graph_queue.push_back(child);
                }
            }
        }
    }

    fn ensure_no_model_order_strategies(&self, lnode: &LNodeRef, nested_graph: &LGraphRef) {
        let (
            cycle_breaking,
            cb_group_order,
            ordering_strategy,
            force_node_model_order,
            crossing_minimization,
        ) = {
            let graph_guard = nested_graph.lock();
            (
                graph_guard
                    .get_property(LayeredOptions::CYCLE_BREAKING_STRATEGY)
                    .unwrap_or(CycleBreakingStrategy::Greedy),
                graph_guard
                    .get_property(
                        LayeredOptions::GROUP_MODEL_ORDER_CB_GROUP_ORDER_STRATEGY,
                    )
                    .unwrap_or(GroupOrderStrategy::OnlyWithinGroup),
                graph_guard
                    .get_property(LayeredOptions::CONSIDER_MODEL_ORDER_STRATEGY)
                    .unwrap_or(OrderingStrategy::None),
                graph_guard
                    .get_property(LayeredOptions::CROSSING_MINIMIZATION_FORCE_NODE_MODEL_ORDER)
                    .unwrap_or(false),
                graph_guard
                    .get_property(LayeredOptions::CROSSING_MINIMIZATION_STRATEGY)
                    .unwrap_or(CrossingMinimizationStrategy::LayerSweep),
            )
        };

        let mut setting: Option<String> = match cycle_breaking {
            CycleBreakingStrategy::ModelOrder => Some(format!(
                "{} MODEL_ORDER",
                LayeredOptions::java_id(LayeredOptions::CYCLE_BREAKING_STRATEGY.id())
            )),
            CycleBreakingStrategy::GreedyModelOrder => Some(format!(
                "{} GREEDY_MODEL_ORDER",
                LayeredOptions::java_id(LayeredOptions::CYCLE_BREAKING_STRATEGY.id())
            )),
            CycleBreakingStrategy::SccConnectivity => Some(format!(
                "{} SCC_CONNECTIVITY",
                LayeredOptions::java_id(LayeredOptions::CYCLE_BREAKING_STRATEGY.id())
            )),
            CycleBreakingStrategy::SccNodeType => Some(format!(
                "{} SCC_NODE_TYPE",
                LayeredOptions::java_id(LayeredOptions::CYCLE_BREAKING_STRATEGY.id())
            )),
            CycleBreakingStrategy::DfsNodeOrder => {
                if cb_group_order == GroupOrderStrategy::Enforced {
                    Some(format!(
                        "{} DFS_NODE_ORDER with {} ENFORCED",
                        LayeredOptions::java_id(LayeredOptions::CYCLE_BREAKING_STRATEGY.id()),
                        LayeredOptions::java_id(
                            LayeredOptions::GROUP_MODEL_ORDER_CB_GROUP_ORDER_STRATEGY.id()
                        )
                    ))
                } else {
                    None
                }
            }
            CycleBreakingStrategy::BfsNodeOrder => {
                if cb_group_order == GroupOrderStrategy::Enforced {
                    Some(format!(
                        "{} BFS_NODE_ORDER with {} ENFORCED",
                        LayeredOptions::java_id(LayeredOptions::CYCLE_BREAKING_STRATEGY.id()),
                        LayeredOptions::java_id(
                            LayeredOptions::GROUP_MODEL_ORDER_CB_GROUP_ORDER_STRATEGY.id()
                        )
                    ))
                } else {
                    None
                }
            }
            _ => None,
        };

        if setting.is_none() && ordering_strategy != OrderingStrategy::None {
            let strategy_name = match ordering_strategy {
                OrderingStrategy::NodesAndEdges => "NODES_AND_EDGES",
                OrderingStrategy::PreferEdges => "PREFER_EDGES",
                OrderingStrategy::PreferNodes => "PREFER_NODES",
                OrderingStrategy::None => "NONE",
            };
            setting = Some(format!(
                "{} {}",
                LayeredOptions::java_id(LayeredOptions::CONSIDER_MODEL_ORDER_STRATEGY.id()),
                strategy_name
            ));
        }

        // Only the barycenter heuristic of the layer sweep crossing minimizer reads the model order
        if setting.is_none()
            && force_node_model_order
            && crossing_minimization == CrossingMinimizationStrategy::LayerSweep
        {
            setting = Some(format!(
                "{} true",
                LayeredOptions::java_id(
                    LayeredOptions::CROSSING_MINIMIZATION_FORCE_NODE_MODEL_ORDER.id()
                )
            ));
        }

        if let Some(setting) = setting {
            // Java `LNode.getDesignation()`: the first non-empty label, else the origin
            // identifier, else the node index.
            let designation = lnode.lock().designation();
            panic!(
                "{}",
                UnsupportedConfigurationException::new(format!(
                    "Node '{designation}' sets {setting}, but it is laid out as part of its parent's hierarchy (hierarchy handling INCLUDE_CHILDREN), which does not support model order strategies in nested graphs. Remove the option or lay this subgraph out with hierarchy handling SEPARATE_CHILDREN."
                ))
            );
        }
    }

    fn import_flat_graph(&mut self, elkgraph: &ElkNodeRef, lgraph: &LGraphRef) {
        let parent_needs_model_order = self.needs_model_order_based_on_parent(elkgraph);
        self.import_flat_graph_nodes(elkgraph, lgraph, parent_needs_model_order);
        self.import_flat_graph_edges(elkgraph, lgraph, parent_needs_model_order);
    }

    fn import_flat_graph_nodes(
        &mut self,
        elkgraph: &ElkNodeRef,
        lgraph: &LGraphRef,
        parent_needs_model_order: bool,
    ) {
        let direction = LGraphUtil::get_direction(lgraph);
        let mut model_order_index = 0i32;
        let mut cb_group_model_orders: FxHashSet<i32> = FxHashSet::default();

        let children: Vec<ElkNodeRef> = {
            let mut graph_mut = elkgraph.borrow_mut();
            graph_mut.children().iter().cloned().collect()
        };
        self.node_map.reserve(children.len());

        for child in children {
            if self.should_skip_node(&child) {
                continue;
            }

            let child_needs_model_order = parent_needs_model_order
                && !self
                    .graph_property(&child, LayeredOptions::CONSIDER_MODEL_ORDER_NO_MODEL_ORDER)
                    .unwrap_or(false);
            if child_needs_model_order {
                self.set_element_model_order_for_node(&child, model_order_index);
                model_order_index += 1;
                if self
                    .has_graph_property(&child, LayeredOptions::GROUP_MODEL_ORDER_CYCLE_BREAKING_ID)
                {
                    if let Some(group_id) = self
                        .graph_property(&child, LayeredOptions::GROUP_MODEL_ORDER_CYCLE_BREAKING_ID)
                    {
                        cb_group_model_orders.insert(group_id);
                    }
                }
            }

            self.transform_node(&child, lgraph, direction, child_needs_model_order);
        }

        {
            let mut graph_guard = lgraph.lock();
            graph_guard.set_property(
                InternalProperties::MAX_MODEL_ORDER_NODES,
                Some(model_order_index),
            );
            graph_guard.set_property(
                InternalProperties::CB_NUM_MODEL_ORDER_GROUPS,
                Some(cb_group_model_orders.len() as i32),
            );
        }
    }

    fn import_flat_graph_edges(
        &mut self,
        elkgraph: &ElkNodeRef,
        lgraph: &LGraphRef,
        needs_model_order: bool,
    ) {
        let mut edge_model_order_index = 0i32;
        self.import_contained_edges(
            elkgraph,
            lgraph,
            needs_model_order,
            &mut edge_model_order_index,
            false,
        );
    }

    /// Transforms the edges that `elkgraph` contains. `lgraph` is the graph of the layout
    /// run: an edge goes to the nested graph of the node that it belongs to, if there is one,
    /// and to `lgraph` otherwise.
    fn import_contained_edges(
        &mut self,
        elkgraph: &ElkNodeRef,
        lgraph: &LGraphRef,
        needs_model_order: bool,
        edge_model_order_index: &mut i32,
        is_hierarchical: bool,
    ) {
        let edges: Vec<ElkEdgeRef> = {
            let mut graph_mut = elkgraph.borrow_mut();
            graph_mut.contained_edges().iter().cloned().collect()
        };

        for edge in edges {
            if is_hierarchical {
                // Java importHierarchicalGraph: "We don't support hyperedges".
                check_edge_validity(&edge);
            }
            if needs_model_order {
                self.set_element_model_order_for_edge(&edge, *edge_model_order_index);
                *edge_model_order_index += 1;
            }
            if !is_hierarchical {
                // Java importFlatGraph reads the end points with ElkGraphUtil.getSourceNode.
                check_simple_edge(&edge);
            }
            let trace_edge_selection = ElkTrace::global().import_edge_selection;
            let edge_id_for_trace = if trace_edge_selection {
                edge.borrow_mut()
                    .element()
                    .identifier()
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| "<no-edge-id>".to_string())
            } else {
                String::new()
            };

            let (
                source_node,
                target_node,
                is_self_loop,
                inside_self_loop_yo,
                edge_no_layout,
                edge_has_no_layout_property,
            ) = {
                let mut edge_mut = edge.borrow_mut();
                let source_node = edge_mut
                    .sources_ro()
                    .get(0)
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node);
                let target_node = edge_mut
                    .targets_ro()
                    .get(0)
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node);
                let is_self_loop = edge_mut.is_selfloop();
                let inside_self_loop_yo = edge_mut
                    .element()
                    .properties_mut()
                    .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                    .unwrap_or(false);
                let edge_no_layout = edge_mut
                    .element()
                    .properties_mut()
                    .get_property(CoreOptions::NO_LAYOUT)
                    .unwrap_or(false);
                let edge_has_no_layout_property = edge_mut
                    .element()
                    .properties_mut()
                    .has_property(CoreOptions::NO_LAYOUT);
                (
                    source_node,
                    target_node,
                    is_self_loop,
                    inside_self_loop_yo,
                    edge_no_layout,
                    edge_has_no_layout_property,
                )
            };

            let (Some(source_node), Some(target_node)) = (source_node, target_node) else {
                if trace_edge_selection {
                    eprintln!(
                        "[import-edge-select] edge={} skip=missing-endpoint-node",
                        edge_id_for_trace
                    );
                }
                continue;
            };

            let source_no_layout = self
                .graph_property(&source_node, CoreOptions::NO_LAYOUT)
                .unwrap_or(false);
            let target_no_layout = self
                .graph_property(&target_node, CoreOptions::NO_LAYOUT)
                .unwrap_or(false);
            // Java importHierarchicalGraph skips an edge if the edge or one of its end points
            // is excluded from layout. importFlatGraph only looks at the edge itself: an edge
            // to an excluded node is transformed and raises an UnsupportedGraphException.
            let endpoint_no_layout = is_hierarchical && (source_no_layout || target_no_layout);
            if edge_no_layout || endpoint_no_layout {
                if trace_edge_selection {
                    let edge_property_ids = edge
                        .borrow_mut()
                        .element()
                        .properties_mut()
                        .iter()
                        .map(|(k, _)| k.as_str())
                        .collect::<Vec<_>>()
                        .join(",");
                    eprintln!(
                        "[import-edge-select] edge={} skip=no-layout edge={} edge_has_no_layout={} inside_yo={} source={} target={} props=[{}]",
                        edge_id_for_trace,
                        edge_no_layout,
                        edge_has_no_layout_property,
                        inside_self_loop_yo,
                        source_no_layout,
                        target_no_layout,
                        edge_property_ids
                    );
                }
                continue;
            }

            let inside_self_loops_enabled = self
                .graph_property(&source_node, CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE)
                .unwrap_or(false);
            let is_inside_self_loop =
                is_self_loop && inside_self_loops_enabled && inside_self_loop_yo;
            if !is_hierarchical && is_inside_self_loop {
                continue;
            }

            if !is_hierarchical {
                // Java importFlatGraph: only transform the edge if it stays in the current
                // level of hierarchy, i.e. it connects two children of `elkgraph` or a child
                // with `elkgraph` itself. Edges that leave the level are left unrouted.
                let source_is_child = source_node
                    .borrow()
                    .parent()
                    .is_some_and(|parent| Rc::ptr_eq(&parent, elkgraph));
                let target_is_child = target_node
                    .borrow()
                    .parent()
                    .is_some_and(|parent| Rc::ptr_eq(&parent, elkgraph));
                let connects_siblings = source_is_child && target_is_child;
                let connects_to_graph = (source_is_child && Rc::ptr_eq(&target_node, elkgraph))
                    ^ (target_is_child && Rc::ptr_eq(&source_node, elkgraph));
                if !(connects_to_graph || connects_siblings) {
                    if trace_edge_selection {
                        eprintln!(
                            "[import-edge-select] edge={} skip=leaves-hierarchy-level",
                            edge_id_for_trace
                        );
                    }
                    continue;
                }
            }

            let parent_elk_graph =
                if is_inside_self_loop || ElkGraphUtil::is_descendant(&target_node, &source_node) {
                    source_node
                } else if ElkGraphUtil::is_descendant(&source_node, &target_node) {
                    target_node
                } else {
                    elkgraph.clone()
                };

            // Java importHierarchicalGraph passes the nested graph of the parent node to
            // transformEdge even if the node has none (it is laid out apart from its parent).
            // transformEdge then fails: with an UnsupportedGraphException if an end point was
            // not transformed, else with a NullPointerException.
            let mut parent_has_no_graph = false;
            let parent_lgraph = if let Some(parent_lnode) = self.node_for(&parent_elk_graph) {
                let nested_graph = parent_lnode.lock().nested_graph();
                nested_graph.unwrap_or_else(|| {
                    parent_has_no_graph = is_hierarchical;
                    lgraph.clone()
                })
            } else {
                lgraph.clone()
            };

            if trace_edge_selection {
                let has_target_graph_origin = {
                    let g = parent_lgraph.lock();
                    g.get_property(InternalProperties::ORIGIN).is_some()
                };
                eprintln!(
                    "[import-edge-select] edge={} inside={} has_target_graph_origin={}",
                    edge_id_for_trace, is_inside_self_loop, has_target_graph_origin
                );
            }

            self.transform_edge(&edge, &parent_elk_graph, &parent_lgraph);
            if parent_has_no_graph {
                panic!(
                    "org.eclipse.elk.core.UnsupportedGraphException: An edge belongs inside a \
                     node that has no graph of its own in this layout run, because the node is \
                     laid out apart from its parent. ELK Java fails for the same graph with a \
                     NullPointerException."
                );
            }
        }

        if !is_hierarchical {
            let parent_graph = {
                let graph_ref = elkgraph.borrow();
                graph_ref.parent()
            };
            if let Some(parent_graph) = parent_graph {
                let parent_edges: Vec<ElkEdgeRef> = {
                    let mut parent_graph_mut = parent_graph.borrow_mut();
                    parent_graph_mut.contained_edges().iter().cloned().collect()
                };

                for edge in parent_edges {
                    // Java: ElkGraphUtil.getSourceNode(elkedge).
                    check_simple_edge(&edge);
                    let (source_node, is_self_loop, inside_self_loop_yo) = {
                        let mut edge_mut = edge.borrow_mut();
                        let source_node = edge_mut
                            .sources_ro()
                            .get(0)
                            .as_ref()
                            .and_then(ElkGraphUtil::connectable_shape_to_node);
                        let is_self_loop = edge_mut.is_selfloop();
                        let inside_self_loop_yo = edge_mut
                            .element()
                            .properties_mut()
                            .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                            .unwrap_or(false);
                        (source_node, is_self_loop, inside_self_loop_yo)
                    };

                    let Some(source_node) = source_node else {
                        continue;
                    };
                    if !Rc::ptr_eq(&source_node, elkgraph) || !is_self_loop {
                        continue;
                    }

                    let inside_self_loops_enabled = self
                        .graph_property(&source_node, CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE)
                        .unwrap_or(false);
                    if inside_self_loops_enabled && inside_self_loop_yo {
                        self.transform_edge(&edge, elkgraph, lgraph);
                    }
                }
            }
        }
    }

    fn should_skip_node(&self, node: &ElkNodeRef) -> bool {
        self.graph_property(node, CoreOptions::NO_LAYOUT)
            .unwrap_or(false)
    }

    fn should_calculate_minimum_graph_size(&self, elkgraph: &ElkNodeRef) -> bool {
        !self
            .graph_property(elkgraph, LayeredOptions::NODE_SIZE_CONSTRAINTS)
            .unwrap_or_else(EnumSet::none_of)
            .is_empty()
    }

    fn calculate_minimum_graph_size(&self, elkgraph: &ElkNodeRef, lgraph: &LGraphRef) {
        let has_parent = elkgraph.borrow().parent().is_some();
        if !has_parent {
            return;
        }

        let mut size_constraints = {
            let graph_guard = lgraph.lock();
            graph_guard
                .get_property(LayeredOptions::NODE_SIZE_CONSTRAINTS)
                .unwrap_or_else(EnumSet::none_of)
        };
        if size_constraints.is_empty() {
            return;
        }

        // Java parity guard: fixed port label placement on hierarchical nodes can carry
        // hand-authored absolute label coordinates. Recomputing and enforcing importer
        // minimums from those fixed coordinates over-constrains some compounds.
        if PortLabelPlacement::is_fixed(
            &self
                .graph_property(elkgraph, CoreOptions::PORT_LABELS_PLACEMENT)
                .unwrap_or_default(),
        ) {
            return;
        }

        if self
            .graph_property(elkgraph, LayeredOptions::PORT_CONSTRAINTS)
            .unwrap_or(PortConstraints::Undefined)
            == PortConstraints::Undefined
        {
            let mut node_mut = elkgraph.borrow_mut();
            node_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut()
                .set_property(
                    LayeredOptions::PORT_CONSTRAINTS,
                    Some(PortConstraints::Free),
                );
        }

        let mut min_size = {
            let graph_guard = lgraph.lock();
            graph_guard
                .get_property(LayeredOptions::NODE_SIZE_MINIMUM)
                .unwrap_or_default()
        };

        // Match Java's importer path:
        // NodeLabelAndSizeCalculator.process(graphAdapter, nodeAdapter, false, true)
        // i.e. compute-only and ignore inside port labels for hierarchical minima.
        let layout_direction = self
            .graph_property(elkgraph, CoreOptions::DIRECTION)
            .unwrap_or(Direction::Right);
        let node_adapter = ElkGraphAdapters::adapt_single_node(elkgraph.clone());
        let calculated_min = NodeLabelAndSizeCalculator::process_with_options(
            &node_adapter,
            layout_direction,
            false,
            true,
        );
        min_size.x = min_size.x.max(calculated_min.x);
        min_size.y = min_size.y.max(calculated_min.y);

        size_constraints.insert(SizeConstraint::MinimumSize);

        {
            let mut graph_guard = lgraph.lock();
            graph_guard.set_property(
                LayeredOptions::NODE_SIZE_CONSTRAINTS,
                Some(size_constraints),
            );
            graph_guard.set_property(LayeredOptions::NODE_SIZE_MINIMUM, Some(min_size));
        }
    }

    fn create_lgraph(&mut self, elkgraph: &ElkNodeRef) -> LGraphRef {
        let lgraph = LGraph::new();

        let node_label_padding = NodeLabelAndSizeCalculator::compute_inside_node_label_padding(
            &ElkGraphAdapters::adapt_single_node(elkgraph.clone()),
            Direction::Right,
        );

        let (properties, padding) = {
            let mut graph_mut = elkgraph.borrow_mut();
            let shape = graph_mut.connectable().shape();
            let props = shape.graph_element().properties().clone();
            let padding = props.get_property(CoreOptions::PADDING).unwrap_or_default();
            (props, padding)
        };

        {
            let mut graph_guard = lgraph.lock();
            graph_guard
                .graph_element()
                .properties_mut()
                .copy_properties(&properties);

            let lpadding = graph_guard.padding();
            lpadding.top = padding.top + node_label_padding.top;
            lpadding.right = padding.right + node_label_padding.right;
            lpadding.bottom = padding.bottom + node_label_padding.bottom;
            lpadding.left = padding.left + node_label_padding.left;

            if ElkTrace::global().compound_width {
                let graph_id = elkgraph
                    .borrow_mut()
                    .connectable()
                    .shape()
                    .graph_element()
                    .identifier()
                    .unwrap_or("<no-id>")
                    .to_owned();
                eprintln!(
                    "[compound-width] create_lgraph: graph={} elk_padding=({},{},{},{}) node_label_padding=({},{},{},{}) lpadding=({},{},{},{})",
                    graph_id,
                    padding.top, padding.right, padding.bottom, padding.left,
                    node_label_padding.top, node_label_padding.right, node_label_padding.bottom, node_label_padding.left,
                    lpadding.top, lpadding.right, lpadding.bottom, lpadding.left,
                );
            }

            let origin_id = self
                .origin_store
                .store(ElkGraphElementRef::Node(elkgraph.clone()));
            graph_guard.set_property(InternalProperties::ORIGIN, Some(Origin::ElkNode(origin_id)));
            graph_guard.set_property(
                InternalProperties::GRAPH_PROPERTIES,
                Some(EnumSet::none_of()),
            );
        }

        lgraph
    }

    fn transform_node(
        &mut self,
        elknode: &ElkNodeRef,
        lgraph: &LGraphRef,
        direction: Direction,
        assign_port_model_order: bool,
    ) -> Option<LNodeRef> {
        let lnode = LNode::new(lgraph);
        let origin_id = self
            .origin_store
            .store(ElkGraphElementRef::Node(elknode.clone()));
        let origin_identifier = node_identifier_path(elknode);

        let (
            labels,
            ports,
            node_is_hierarchical,
            check_inside_self_loops,
            port_constraints,
            is_comment_box,
            is_hypernode,
        ) = {
            let mut node_mut = elknode.borrow_mut();
            let node_is_hierarchical = node_mut.is_hierarchical();
            let ports: Vec<ElkPortRef> = node_mut.ports().iter().cloned().collect();
            let shape = node_mut.connectable().shape();
            let position = (shape.x(), shape.y());
            let size = (shape.width(), shape.height());
            let graph_elem = shape.graph_element();
            let labels: Vec<ElkLabelRef> = graph_elem.labels().iter().cloned().collect();
            let elk_props = graph_elem.properties();

            let mut node_guard = lnode.lock();
            let (check_inside_self_loops, port_constraints, is_comment_box, is_hypernode) =
                if elk_props.is_empty() {
                    node_guard.set_property(
                        LayeredOptions::PORT_CONSTRAINTS,
                        Some(PortConstraints::Free),
                    );
                    (false, PortConstraints::Free, false, false)
                } else {
                    node_guard
                        .shape()
                        .graph_element()
                        .properties_mut()
                        .copy_properties(elk_props);
                    let check_inside_self_loops = elk_props
                        .get_property(CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE)
                        .unwrap_or(false);
                    if let Some(partition) =
                        elk_props.get_property(CoreOptions::PARTITIONING_PARTITION)
                    {
                        node_guard
                            .set_property(CoreOptions::PARTITIONING_PARTITION, Some(partition));
                    }
                    let mut port_constraints = elk_props
                        .get_property(LayeredOptions::PORT_CONSTRAINTS)
                        .unwrap_or(PortConstraints::Undefined);
                    if port_constraints == PortConstraints::Undefined {
                        node_guard.set_property(
                            LayeredOptions::PORT_CONSTRAINTS,
                            Some(PortConstraints::Free),
                        );
                        port_constraints = PortConstraints::Free;
                    }
                    let is_comment_box = elk_props
                        .get_property(LayeredOptions::COMMENT_BOX)
                        .unwrap_or(false);
                    let is_hypernode = elk_props
                        .get_property(LayeredOptions::HYPERNODE)
                        .unwrap_or(false);
                    (
                        check_inside_self_loops,
                        port_constraints,
                        is_comment_box,
                        is_hypernode,
                    )
                };

            let pos = node_guard.shape().position();
            pos.x = position.0;
            pos.y = position.1;
            let size_vec = node_guard.shape().size();
            size_vec.x = size.0;
            size_vec.y = size.1;
            node_guard.set_property(InternalProperties::ORIGIN, Some(Origin::ElkNode(origin_id)));
            node_guard.set_origin_identifier(origin_identifier);
            if node_is_hierarchical {
                node_guard.set_property(InternalProperties::COMPOUND_NODE, Some(true));
            }
            (
                labels,
                ports,
                node_is_hierarchical,
                check_inside_self_loops,
                port_constraints,
                is_comment_box,
                is_hypernode,
            )
        };
        if !node_is_hierarchical && check_inside_self_loops && self.has_inside_self_loop_edge(elknode)
        {
            lnode
                .lock()
                .set_property(InternalProperties::COMPOUND_NODE, Some(true));
        }

        if ElkTrace::global().import_port_order {
            let node_id = elknode
                .borrow_mut()
                .connectable()
                .shape()
                .graph_element()
                .identifier()
                .unwrap_or("<no-node-id>")
                .to_owned();
            let port_ids = ports
                .iter()
                .map(|port| {
                    port.borrow_mut()
                        .connectable()
                        .shape()
                        .graph_element()
                        .identifier()
                        .unwrap_or("<no-port-id>")
                        .to_owned()
                })
                .collect::<Vec<_>>()
                .join(", ");
            eprintln!(
                "rust-import-port-order: node={} ports=[{}]",
                node_id, port_ids
            );
        }

        let initial_graph_properties = {
            let mut graph_guard = lgraph.lock();
            graph_guard.layerless_nodes_mut().push(lnode.clone());
            graph_guard
                .get_property(InternalProperties::GRAPH_PROPERTIES)
                .unwrap_or_else(EnumSet::none_of)
        };
        let mut graph_properties = initial_graph_properties;
        self.node_map.insert(origin_id, lnode.clone());

        if port_constraints != PortConstraints::Free {
            graph_properties.insert(GraphProperties::NonFreePorts);
        }

        for (port_index, port) in ports.into_iter().enumerate() {
            if assign_port_model_order {
                self.set_element_model_order_for_port(&port, port_index as i32);
            }
            if self
                .graph_property(&port, CoreOptions::NO_LAYOUT)
                .unwrap_or(false)
            {
                continue;
            }
            self.transform_port(
                &port,
                &lnode,
                &mut graph_properties,
                direction,
                port_constraints,
            );
        }

        for label in labels {
            let (no_layout, text) = {
                let mut label_mut = label.borrow_mut();
                let no_layout = label_mut
                    .shape()
                    .graph_element()
                    .properties_mut()
                    .get_property(CoreOptions::NO_LAYOUT)
                    .unwrap_or(false);
                let text = label_mut.text().to_owned();
                (no_layout, text)
            };
            if no_layout || text.is_empty() {
                continue;
            }
            let llabel = self.transform_label(&label);
            {
                let mut node_guard = lnode.lock();
                node_guard.labels_mut().push(llabel);
            }
        }

        if is_comment_box {
            graph_properties.insert(GraphProperties::Comments);
        }

        if is_hypernode {
            graph_properties.insert(GraphProperties::Hypernodes);
            graph_properties.insert(GraphProperties::Hyperedges);
            {
                let mut node_guard = lnode.lock();
                node_guard.set_property(
                    LayeredOptions::PORT_CONSTRAINTS,
                    Some(PortConstraints::Free),
                );
            }
        }

        if graph_properties != initial_graph_properties {
            let mut graph_guard = lgraph.lock();
            graph_guard.set_property(InternalProperties::GRAPH_PROPERTIES, Some(graph_properties));
        }

        Some(lnode)
    }

    fn transform_port(
        &mut self,
        elkport: &ElkPortRef,
        lnode: &LNodeRef,
        graph_properties: &mut EnumSet<GraphProperties>,
        layout_direction: Direction,
        port_constraints: PortConstraints,
    ) -> Option<LPortRef> {
        let lport = LPort::new();
        LPort::set_node(&lport, Some(lnode.clone()));
        let origin_id = self
            .origin_store
            .store(ElkGraphElementRef::Port(elkport.clone()));

        let (properties, position, size, labels, anchor) = {
            let mut port_mut = elkport.borrow_mut();
            let shape = port_mut.connectable().shape();
            let props = shape.graph_element().properties().clone();
            let position = (shape.x(), shape.y());
            let size = (shape.width(), shape.height());
            let labels: Vec<ElkLabelRef> = shape.graph_element().labels().iter().cloned().collect();
            let anchor = props.get_property(CoreOptions::PORT_ANCHOR);
            (props, position, size, labels, anchor)
        };

        {
            let mut port_guard = lport.lock();
            port_guard
                .shape()
                .graph_element()
                .properties_mut()
                .copy_properties(&properties);
            let pos = port_guard.shape().position();
            pos.x = position.0;
            pos.y = position.1;
            let size_vec = port_guard.shape().size();
            size_vec.x = size.0;
            size_vec.y = size.1;

            // Java parity: non-external ports keep the model-provided side (possibly Undefined)
            // and rely on LGraphUtil.initializePort / later processors for further resolution.
            let port_side = self
                .graph_property(elkport, LayeredOptions::PORT_SIDE)
                .unwrap_or(PortSide::Undefined);
            port_guard.set_side(port_side);

            port_guard.set_property(InternalProperties::ORIGIN, Some(Origin::ElkPort(origin_id)));
            if ElkGraphAdapters::adapt_single_port(elkport.clone()).has_compound_connections() {
                port_guard.set_property(InternalProperties::INSIDE_CONNECTIONS, Some(true));
            }
        }

        // Initialize port side, border offset, ratio, and anchor (Java: LGraphUtil.initializePort)
        LGraphUtil::initialize_port(&lport, port_constraints, layout_direction, anchor);

        let port_side = lport
            .lock().side();
        match layout_direction {
            Direction::Left | Direction::Right => {
                if port_side == PortSide::North || port_side == PortSide::South {
                    graph_properties.insert(GraphProperties::NorthSouthPorts);
                }
            }
            Direction::Up | Direction::Down
                if (port_side == PortSide::East || port_side == PortSide::West) => {
                    graph_properties.insert(GraphProperties::NorthSouthPorts);
                }
            _ => {}
        }

        self.port_map.insert(origin_id, lport.clone());

        for label in labels {
            let (no_layout, text) = {
                let mut label_mut = label.borrow_mut();
                let no_layout = label_mut
                    .shape()
                    .graph_element()
                    .properties_mut()
                    .get_property(CoreOptions::NO_LAYOUT)
                    .unwrap_or(false);
                let text = label_mut.text().to_owned();
                (no_layout, text)
            };
            if no_layout || text.is_empty() {
                continue;
            }
            let llabel = self.transform_label(&label);
            {
                let mut port_guard = lport.lock();
                port_guard.labels_mut().push(llabel);
            }
        }
        Some(lport)
    }

    /// Transforms the edge. `elkparent` is the node of the original graph that is transformed
    /// into `lgraph` (Java `transformEdge(elkedge, elkparent, lgraph)`).
    fn transform_edge(&mut self, elkedge: &ElkEdgeRef, elkparent: &ElkNodeRef, lgraph: &LGraphRef) {
        check_edge_validity(elkedge);
        let (sources, targets, properties, labels, edge_id, edge_section) = {
            let mut edge_mut = elkedge.borrow_mut();
            let sources: Vec<ElkConnectableShapeRef> =
                edge_mut.sources_ro().iter().collect();
            let targets: Vec<ElkConnectableShapeRef> =
                edge_mut.targets_ro().iter().collect();
            let props = edge_mut.element().properties().clone();
            let labels: Vec<ElkLabelRef> = edge_mut.element().labels().iter().cloned().collect();
            let edge_id = edge_mut
                .element()
                .identifier()
                .map(|id| id.to_string())
                .unwrap_or_else(|| "<no-edge-id>".to_string());
            let edge_section = edge_mut.sections().iter().next().cloned();
            (sources, targets, props, labels, edge_id, edge_section)
        };
        let trace_edge_origin_map = ElkTrace::global().edge_origin_map;

        let Some(source_shape) = sources.first() else {
            return;
        };
        let Some(target_shape) = targets.first() else {
            return;
        };

        let (Some(source_end), Some(target_end)) = (
            self.resolve_edge_end(source_shape),
            self.resolve_edge_end(target_shape),
        ) else {
            panic!(
                "org.eclipse.elk.core.UnsupportedGraphException: The source or the target of edge {} could not be found. This usually happens when an edge connects a node laid out by ELK Layered to a node in another level of hierarchy laid out by either another instance of ELK Layered or another layout algorithm alltogether. The former can be solved by setting the hierarchyHandling option to INCLUDE_CHILDREN.",
                java_edge_string(elkedge, &sources, &targets)
            );
        };

        // Java transformEdge: create the source and target ports if they do not exist yet.
        // For a node with fixed port sides, the end point of the edge's first section says
        // where the new port is, and with that on which side.
        let source_port = match source_end {
            EdgeEnd::Port(port) => port,
            EdgeEnd::Node(source_lnode) => {
                let mut port_type = PortType::Output;
                let mut source_point = None;
                if let Some(section) = edge_section
                    .as_ref()
                    .filter(|_| has_fixed_port_sides(&source_lnode))
                {
                    let (start_x, start_y) = {
                        let section_ref = section.borrow();
                        (section_ref.start_x(), section_ref.start_y())
                    };
                    // The coordinates need to be relative to the transformed graph.
                    let mut point = ElkUtil::to_relative(
                        ElkUtil::to_absolute(
                            KVector::with_values(start_x, start_y),
                            elkedge.borrow().containing_node(),
                        ),
                        Some(elkparent.clone()),
                    );
                    // A hierarchical edge here goes from the node to one of its descendants:
                    // the port is an external source port.
                    let target_inside_source = match (
                        ElkGraphUtil::connectable_shape_to_node(source_shape),
                        ElkGraphUtil::connectable_shape_to_node(target_shape),
                    ) {
                        (Some(source_node), Some(target_node)) => {
                            ElkGraphUtil::is_descendant(&target_node, &source_node)
                        }
                        _ => false,
                    };
                    if target_inside_source {
                        port_type = PortType::Input;
                        let position = *source_lnode.lock().shape().position_ref();
                        point.add(&position);
                    }
                    source_point = Some(point);
                }
                LGraphUtil::create_port(&source_lnode, source_point, port_type, lgraph)
            }
        };
        let target_port = match target_end {
            EdgeEnd::Port(port) => port,
            EdgeEnd::Node(target_lnode) => {
                let target_point = edge_section
                    .as_ref()
                    .filter(|_| has_fixed_port_sides(&target_lnode))
                    .map(|section| {
                        let (end_x, end_y) = {
                            let section_ref = section.borrow();
                            (section_ref.end_x(), section_ref.end_y())
                        };
                        ElkUtil::to_relative(
                            ElkUtil::to_absolute(
                                KVector::with_values(end_x, end_y),
                                elkedge.borrow().containing_node(),
                            ),
                            Some(elkparent.clone()),
                        )
                    });
                // Java creates the target port in the graph of the target node.
                let target_graph = target_lnode
                    .lock()
                    .graph()
                    .unwrap_or_else(|| lgraph.clone());
                LGraphUtil::create_port(&target_lnode, target_point, PortType::Input, &target_graph)
            }
        };

        if ElkTrace::global().inside_yo {
            let has_inside_yo = properties.has_property(CoreOptions::INSIDE_SELF_LOOPS_YO);
            let inside_self_loops = properties
                .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                .unwrap_or(false);
            eprintln!(
                "[import-edge] edge={} has_inside_yo={} inside_yo={}",
                edge_id, has_inside_yo, inside_self_loops
            );
        }
        if let (Some(source_node), Some(target_node)) = (
            ElkGraphUtil::connectable_shape_to_node(source_shape),
            ElkGraphUtil::connectable_shape_to_node(target_shape),
        ) {
            let source_inside = ElkGraphUtil::is_descendant(&target_node, &source_node);
            let target_inside = ElkGraphUtil::is_descendant(&source_node, &target_node);

            if source_inside {
                {
                    let mut port_guard = source_port.lock();
                    port_guard.set_property(InternalProperties::INSIDE_CONNECTIONS, Some(true));
                }
            }
            if target_inside {
                {
                    let mut port_guard = target_port.lock();
                    port_guard.set_property(InternalProperties::INSIDE_CONNECTIONS, Some(true));
                }
            }
        }

        let ledge = LEdge::new();
        LEdge::set_source(&ledge, Some(source_port));
        LEdge::set_target(&ledge, Some(target_port));

        let mut graph_properties = {
            let graph_guard = lgraph.lock();
            graph_guard.get_property(InternalProperties::GRAPH_PROPERTIES)
                .unwrap_or_else(EnumSet::none_of)
        };

        // Java parity: self loops and hyperedges are tracked while importing edges.
        let is_self_loop = {
            let edge_guard = ledge.lock();
            edge_guard.is_self_loop()
        };
        if is_self_loop {
            graph_properties.insert(GraphProperties::SelfLoops);
        }

        let is_hyperedge = {
            let edge_guard = ledge.lock();
            let source_counts = edge_guard.source().map(|source| {
                let port_guard = source.lock();
                (port_guard.incoming_edges().len(), port_guard.outgoing_edges().len())
            });
            let target_counts = edge_guard.target().map(|target| {
                let port_guard = target.lock();
                (port_guard.incoming_edges().len(), port_guard.outgoing_edges().len())
            });
            source_counts
                .is_some_and(|(inc, out)| inc > 1 || out > 1)
                || target_counts.is_some_and(|(inc, out)| inc > 1 || out > 1)
        };
        if is_hyperedge {
            graph_properties.insert(GraphProperties::Hyperedges);
        }

        {
            let mut edge_guard = ledge.lock();
            edge_guard
                .graph_element()
                .properties_mut()
                .copy_properties(&properties);
            edge_guard
                .graph_element()
                .properties_mut()
                .set_property(CoreOptions::NO_LAYOUT, Some(false));
            let origin_id = self
                .origin_store
                .store(ElkGraphElementRef::Edge(elkedge.clone()));
            edge_guard.set_property(InternalProperties::ORIGIN, Some(Origin::ElkEdge(origin_id)));
            self.origin_store.register_ledge(origin_id, ledge.clone());

            if trace_edge_origin_map {
                let source_id = Self::connectable_shape_identifier(source_shape);
                let target_id = Self::connectable_shape_identifier(target_shape);
                eprintln!(
                    "[edge-origin-map] edge_origin={} edge_id={} source_shape={} target_shape={}",
                    origin_id, edge_id, source_id, target_id
                );
            }

            for label in labels {
                let (no_layout, text) = {
                    let mut label_mut = label.borrow_mut();
                    let no_layout = label_mut
                        .shape()
                        .graph_element()
                        .properties_mut()
                        .get_property(CoreOptions::NO_LAYOUT)
                        .unwrap_or(false);
                    let text = label_mut.text().to_owned();
                    (no_layout, text)
                };
                if no_layout || text.is_empty() {
                    continue;
                }

                let llabel = self.transform_label(&label);
                let placement = {
                    let label_guard = llabel.lock();
                    label_guard.get_property(LayeredOptions::EDGE_LABELS_PLACEMENT)
                        .unwrap_or(EdgeLabelPlacement::Center)
                };
                match placement {
                    EdgeLabelPlacement::Head | EdgeLabelPlacement::Tail => {
                        graph_properties.insert(GraphProperties::EndLabels);
                    }
                    EdgeLabelPlacement::Center => {
                        graph_properties.insert(GraphProperties::CenterLabels);
                        {
                            let mut label_guard = llabel.lock();
                            label_guard.set_property(
                                LayeredOptions::EDGE_LABELS_PLACEMENT,
                                Some(EdgeLabelPlacement::Center),
                            );
                        }
                    }
                }
                edge_guard.labels_mut().push(llabel);
            }

            if let (Some(top_level_elkgraph), Some(top_level_lgraph)) =
                (&self.top_level_elkgraph, &self.top_level_lgraph)
            {
                let coord_origin = self.find_coordinate_system_origin(
                    elkedge,
                    top_level_elkgraph,
                    top_level_lgraph,
                );
                edge_guard.set_property(InternalProperties::COORDINATE_SYSTEM_ORIGIN, coord_origin.as_ref().map(Arc::downgrade));
            }
        };

        {
            let mut graph_guard = lgraph.lock();
            graph_guard.set_property(InternalProperties::GRAPH_PROPERTIES, Some(graph_properties));
        }
    }

    fn connectable_shape_identifier(shape: &ElkConnectableShapeRef) -> String {
        match shape {
            ElkConnectableShapeRef::Node(node) => node
                .borrow_mut()
                .connectable()
                .shape()
                .graph_element()
                .identifier()
                .unwrap_or("<no-node-id>")
                .to_owned(),
            ElkConnectableShapeRef::Port(port) => port
                .borrow_mut()
                .connectable()
                .shape()
                .graph_element()
                .identifier()
                .unwrap_or("<no-port-id>")
                .to_owned(),
        }
    }

    fn find_coordinate_system_origin(
        &self,
        elkedge: &ElkEdgeRef,
        top_level_elkgraph: &ElkNodeRef,
        top_level_lgraph: &LGraphRef,
    ) -> Option<LGraphRef> {
        let (sources, targets, containing_node) = {
            let edge_ref = elkedge.borrow();
            let sources = edge_ref.sources_ro().iter().collect::<Vec<_>>();
            let targets = edge_ref.targets_ro().iter().collect::<Vec<_>>();
            let containing_node = edge_ref.containing_node();
            (sources, targets, containing_node)
        };

        let source = sources
            .first()
            .and_then(ElkGraphUtil::connectable_shape_to_node)?;
        let target = targets
            .first()
            .and_then(ElkGraphUtil::connectable_shape_to_node)?;

        let source_parent = source.borrow().parent();
        let target_parent = target.borrow().parent();
        match (source_parent, target_parent) {
            (Some(sp), Some(tp)) if Rc::ptr_eq(&sp, &tp) => return None,
            (None, None) => return None,
            _ => {}
        }

        if ElkGraphUtil::is_descendant(&target, &source) {
            return None;
        }

        let origin = containing_node?;
        if Rc::ptr_eq(&origin, top_level_elkgraph) {
            return Some(top_level_lgraph.clone());
        }

        let origin_id = self
            .origin_store
            .get_id(&ElkGraphElementRef::Node(origin.clone()))?;
        let lnode = self.node_map.get(&origin_id)?;
        lnode
            .lock().nested_graph()
    }

    fn transform_label(&mut self, elklabel: &ElkLabelRef) -> LLabelRef {
        let origin_id = self
            .origin_store
            .store(ElkGraphElementRef::Label(elklabel.clone()));
        let (text, position, size, properties) = {
            let mut label_mut = elklabel.borrow_mut();
            let text = label_mut.text().to_owned();
            let shape = label_mut.shape();
            let position = (shape.x(), shape.y());
            let size = (shape.width(), shape.height());
            let props = shape.graph_element().properties().clone();
            (text, position, size, props)
        };

        let llabel = Arc::new(Mutex::new(LLabel::with_text(text)));
        {
            let mut label_guard = llabel.lock();
            label_guard
                .shape()
                .graph_element()
                .properties_mut()
                .copy_properties(&properties);
            let pos = label_guard.shape().position();
            pos.x = position.0;
            pos.y = position.1;
            let size_vec = label_guard.shape().size();
            size_vec.x = size.0;
            size_vec.y = size.1;
            label_guard.set_property(
                InternalProperties::ORIGIN,
                Some(Origin::ElkLabel(origin_id)),
            );
        }

        self.label_map.insert(origin_id, llabel.clone());
        llabel
    }

    /// The transformed end point of an edge: the port that the shape was transformed into
    /// or, for a shape without one, the node that gets a new port for the edge. `None` if
    /// the node is not part of the current layout run.
    fn resolve_edge_end(&mut self, shape: &ElkConnectableShapeRef) -> Option<EdgeEnd> {
        match shape {
            ElkConnectableShapeRef::Port(port) => {
                let origin_id = self
                    .origin_store
                    .store(ElkGraphElementRef::Port(port.clone()));
                if let Some(existing) = self.port_map.get(&origin_id) {
                    return Some(EdgeEnd::Port(existing.clone()));
                }
                let parent = port.borrow().parent()?;
                let lnode = match self.node_for(&parent) {
                    Some(n) => n,
                    None => {
                        if ElkTrace::global().compound_width {
                            let parent_id = parent
                                .borrow_mut()
                                .connectable()
                                .shape()
                                .graph_element()
                                .identifier()
                                .unwrap_or("<no-id>")
                                .to_owned();
                            let port_id = port
                                .borrow_mut()
                                .connectable()
                                .shape()
                                .graph_element()
                                .identifier()
                                .unwrap_or("<no-port-id>")
                                .to_owned();
                            eprintln!(
                                "[compound-width] resolve_port FAILED: port={} parent_node={} not in node_map",
                                port_id, parent_id
                            );
                        }
                        return None;
                    }
                };
                // Java transformEdge: a port without a counterpart was excluded from
                // layout (transformNode skips it). The edge then only has the port's node
                // and gets a new port there, like an edge that names the node itself.
                Some(EdgeEnd::Node(lnode))
            }
            ElkConnectableShapeRef::Node(node) => self.node_for(node).map(EdgeEnd::Node),
        }
    }

    fn node_for(&mut self, node: &ElkNodeRef) -> Option<LNodeRef> {
        let origin_id = self
            .origin_store
            .store(ElkGraphElementRef::Node(node.clone()));
        self.node_map.get(&origin_id).cloned()
    }

    fn ensure_defined_port_side(&self, lgraph: &LGraphRef, elkport: &ElkPortRef) {
        let direction = LGraphUtil::get_direction(lgraph);
        let port_constraints = {
            let graph_guard = lgraph.lock();
            graph_guard.get_property(LayeredOptions::PORT_CONSTRAINTS)
                .unwrap_or(PortConstraints::Undefined)
        };

        let mut port_side = self
            .graph_property(elkport, LayeredOptions::PORT_SIDE)
            .unwrap_or(PortSide::Undefined);

        if !port_constraints.is_side_fixed() {
            let net_flow = self.calculate_external_port_net_flow(elkport);
            if net_flow > 0 {
                port_side = PortSide::from_direction(direction);
            } else {
                port_side = PortSide::from_direction(direction).opposed();
            }
        } else if port_side == PortSide::Undefined {
            let calculated = ElkUtil::calc_port_side(elkport, direction);
            if calculated != PortSide::Undefined {
                port_side = calculated;
            } else {
                port_side = PortSide::from_direction(direction);
            }
        }

        let mut port_mut = elkport.borrow_mut();
        port_mut
            .connectable()
            .shape()
            .graph_element()
            .properties_mut()
            .set_property(LayeredOptions::PORT_SIDE, Some(port_side));
    }

    fn check_external_ports(
        &self,
        elkgraph: &ElkNodeRef,
        graph_properties: &mut EnumSet<GraphProperties>,
    ) {
        let enable_self_loops = self
            .graph_property(elkgraph, CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE)
            .unwrap_or(false);
        let port_label_placement = self
            .graph_property(elkgraph, CoreOptions::PORT_LABELS_PLACEMENT)
            .unwrap_or_else(PortLabelPlacement::outside);

        let ports: Vec<ElkPortRef> = {
            let mut graph_mut = elkgraph.borrow_mut();
            graph_mut.ports().iter().cloned().collect()
        };

        let mut has_external_ports = false;
        let mut has_hyperedges = false;

        for port in ports {
            if has_external_ports && has_hyperedges {
                break;
            }

            let mut external_port_edges = 0;
            let incident_edges = ElkGraphUtil::all_incident_edges_for_shape(
                &ElkConnectableShapeRef::Port(port.clone()),
            );
            for edge in incident_edges {
                let (
                    port_is_source,
                    port_is_target,
                    source_shape,
                    target_shape,
                    is_self_loop,
                    inside_loop,
                ) = {
                    let mut edge_mut = edge.borrow_mut();
                    let port_is_source = edge_mut.sources_ro().iter().any(|shape| {
                        matches!(shape, ElkConnectableShapeRef::Port(p) if Rc::ptr_eq(&p, &port))
                    });
                    let port_is_target = edge_mut.targets_ro().iter().any(|shape| {
                        matches!(shape, ElkConnectableShapeRef::Port(p) if Rc::ptr_eq(&p, &port))
                    });
                    let source_shape = edge_mut.sources_ro().get(0);
                    let target_shape = edge_mut.targets_ro().get(0);
                    let is_self_loop = edge_mut.is_selfloop();
                    let inside_loop = edge_mut
                        .element()
                        .properties_mut()
                        .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                        .unwrap_or(false);
                    (
                        port_is_source,
                        port_is_target,
                        source_shape,
                        target_shape,
                        is_self_loop,
                        inside_loop,
                    )
                };

                let is_inside_self_loop = enable_self_loops && is_self_loop && inside_loop;
                let connects_to_child = if port_is_source {
                    target_shape
                        .and_then(|shape| ElkGraphUtil::connectable_shape_to_node(&shape))
                        .and_then(|node| node.borrow().parent())
                        .is_some_and(|parent| Rc::ptr_eq(&parent, elkgraph))
                } else if port_is_target {
                    source_shape
                        .and_then(|shape| ElkGraphUtil::connectable_shape_to_node(&shape))
                        .and_then(|node| node.borrow().parent())
                        .is_some_and(|parent| Rc::ptr_eq(&parent, elkgraph))
                } else {
                    false
                };

                if is_inside_self_loop || connects_to_child {
                    external_port_edges += 1;
                    if external_port_edges > 1 {
                        break;
                    }
                }
            }

            if external_port_edges > 0 {
                has_external_ports = true;
            } else {
                let label_count = port
                    .borrow_mut()
                    .connectable()
                    .shape()
                    .graph_element()
                    .labels()
                    .len();
                if port_label_placement.contains(&PortLabelPlacement::Inside) && label_count > 0 {
                    has_external_ports = true;
                }
            }

            if external_port_edges > 1 {
                has_hyperedges = true;
            }
        }

        if has_external_ports {
            graph_properties.insert(GraphProperties::ExternalPorts);
        }
        if has_hyperedges {
            graph_properties.insert(GraphProperties::Hyperedges);
        }
    }

    fn transform_external_port(
        &mut self,
        elkgraph: &ElkNodeRef,
        lgraph: &LGraphRef,
        elkport: &ElkPortRef,
    ) {
        let (port_x, port_y, port_width, port_height, port_side, labels) = {
            let mut port_mut = elkport.borrow_mut();
            let shape = port_mut.connectable().shape();
            let port_side = shape
                .graph_element()
                .properties_mut()
                .get_property(LayeredOptions::PORT_SIDE)
                .unwrap_or(PortSide::Undefined);
            let labels: Vec<ElkLabelRef> = shape.graph_element().labels().iter().cloned().collect();
            (
                shape.x(),
                shape.y(),
                shape.width(),
                shape.height(),
                port_side,
                labels,
            )
        };

        let port_position =
            KVector::with_values(port_x + port_width / 2.0, port_y + port_height / 2.0);
        let port_size = KVector::with_values(port_width, port_height);
        let net_flow = self.calculate_external_port_net_flow(elkport);
        let port_constraints = self
            .graph_property(elkgraph, LayeredOptions::PORT_CONSTRAINTS)
            .unwrap_or(PortConstraints::Undefined);
        let layout_direction = LGraphUtil::get_direction(lgraph);

        let graph_size = {
            let mut graph_mut = elkgraph.borrow_mut();
            let shape = graph_mut.connectable().shape();
            KVector::with_values(shape.width(), shape.height())
        };

        let needs_border_offset = {
            let mut port_mut = elkport.borrow_mut();
            let props = port_mut
                .connectable()
                .shape()
                .graph_element()
                .properties_mut();
            !props.has_property(LayeredOptions::PORT_BORDER_OFFSET)
        };
        let port_border_offset = if needs_border_offset {
            if port_x == 0.0 && port_y == 0.0 {
                0.0
            } else {
                ElkUtil::calc_port_offset(elkport, port_side)
            }
        } else {
            0.0
        };

        let dummy = {
            let mut port_mut = elkport.borrow_mut();
            let shape = port_mut.connectable().shape();
            let props = shape.graph_element().properties_mut();
            if needs_border_offset {
                props.set_property(LayeredOptions::PORT_BORDER_OFFSET, Some(port_border_offset));
            }
            LGraphUtil::create_external_port_dummy(
                props,
                port_constraints,
                port_side,
                net_flow,
                Some(&graph_size),
                &port_position,
                &port_size,
                layout_direction,
                lgraph,
            )
        };

        let origin_id = self
            .origin_store
            .store(ElkGraphElementRef::Port(elkport.clone()));
        {
            let mut dummy_guard = dummy.lock();
            dummy_guard.set_property(InternalProperties::ORIGIN, Some(Origin::ElkPort(origin_id)));
            dummy_guard.set_origin_identifier(port_identifier_path(elkport));
            dummy_guard.set_property(
                CoreOptions::PORT_LABELS_PLACEMENT,
                Some(PortLabelPlacement::outside()),
            );
        }

        let dummy_port = {
            let dummy_guard = dummy.lock();
            dummy_guard.ports().first().cloned()
        };
        if let Some(dummy_port) = &dummy_port {
            {
                let mut dummy_port_guard = dummy_port.lock();
                dummy_port_guard
                    .set_connected_to_external_nodes(self.is_connected_to_external_nodes(elkport));
            }
        }

        let port_label_placement = self
            .graph_property(elkgraph, CoreOptions::PORT_LABELS_PLACEMENT)
            .unwrap_or_else(PortLabelPlacement::outside);
        let inside_port_labels = port_label_placement.contains(&PortLabelPlacement::Inside);
        let port_labels_fixed = PortLabelPlacement::is_fixed(&port_label_placement);

        for label in labels {
            let (text, no_layout, label_position, label_size) = {
                let mut label_mut = label.borrow_mut();
                let text = label_mut.text().to_owned();
                let no_layout = label_mut
                    .shape()
                    .graph_element()
                    .properties_mut()
                    .get_property(CoreOptions::NO_LAYOUT)
                    .unwrap_or(false);
                let shape = label_mut.shape();
                let position = KVector::with_values(shape.x(), shape.y());
                let size = KVector::with_values(shape.width(), shape.height());
                (text, no_layout, position, size)
            };

            if no_layout || text.is_empty() {
                continue;
            }

            let llabel = self.transform_label(&label);
            if let Some(dummy_port) = &dummy_port {
                {
                    let mut dummy_port_guard = dummy_port.lock();
                    dummy_port_guard.labels_mut().push(llabel.clone());
                }
            }

            if !inside_port_labels {
                let inside_part = if port_labels_fixed {
                    ElkUtil::compute_inside_part(
                        &label_position,
                        &label_size,
                        &port_size,
                        0.0,
                        port_side,
                    )
                } else {
                    0.0
                };
                {
                    let mut label_guard = llabel.lock();
                    match port_side {
                        PortSide::East | PortSide::West => {
                            label_guard.shape().size().x = inside_part;
                        }
                        PortSide::North | PortSide::South => {
                            label_guard.shape().size().y = inside_part;
                        }
                        PortSide::Undefined => {}
                    }
                }
            }
        }

        // Java reads the label spacings from `elkgraph.getParent()`, which fails with a
        // `NullPointerException` for the root graph: an external port of the root graph (a port
        // with an edge to a child, or with inside labels) is not supported.
        let Some(parent) = elkgraph.borrow().parent() else {
            panic!(
                "org.eclipse.elk.core.UnsupportedGraphException: The root graph has an external \
                 port (a port with an edge to a child of the graph, or with labels placed \
                 inside); only the ports of nested graphs can be external ports."
            );
        };
        {
            let mut dummy_guard = dummy.lock();
            let spacing_label_port_horizontal = self
                .graph_property(&parent, LayeredOptions::SPACING_LABEL_PORT_HORIZONTAL)
                .unwrap_or(1.0);
            let spacing_label_port_vertical = self
                .graph_property(&parent, LayeredOptions::SPACING_LABEL_PORT_VERTICAL)
                .unwrap_or(1.0);
            let spacing_label_label = self
                .graph_property(&parent, LayeredOptions::SPACING_LABEL_LABEL)
                .unwrap_or(0.0);
            dummy_guard.set_property(
                LayeredOptions::SPACING_LABEL_PORT_HORIZONTAL,
                Some(spacing_label_port_horizontal),
            );
            dummy_guard.set_property(
                LayeredOptions::SPACING_LABEL_PORT_VERTICAL,
                Some(spacing_label_port_vertical),
            );
            dummy_guard.set_property(
                LayeredOptions::SPACING_LABEL_LABEL,
                Some(spacing_label_label),
            );
        }

        {
            let mut graph_guard = lgraph.lock();
            graph_guard.layerless_nodes_mut().push(dummy.clone());
        }

        if let Some(dummy_port) = dummy_port {
            self.port_map.insert(origin_id, dummy_port);
        }
    }

    fn calculate_external_port_net_flow(&self, elkport: &ElkPortRef) -> i32 {
        let elkgraph = elkport
            .borrow()
            .parent()
            .expect("port must have a parent node");
        let inside_self_loops_enabled = self
            .graph_property(&elkgraph, CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE)
            .unwrap_or(false);

        let mut output_port_vote = 0;
        let mut input_port_vote = 0;

        let outgoing_edges = {
            let mut port_mut = elkport.borrow_mut();
            port_mut
                .connectable()
                .outgoing_edges()
                .iter()
                .collect::<Vec<_>>()
        };
        for edge in outgoing_edges {
            let (is_self_loop, inside_loop, target_node) = {
                let mut edge_mut = edge.borrow_mut();
                let is_self_loop = edge_mut.is_selfloop();
                let inside_loop = edge_mut
                    .element()
                    .properties_mut()
                    .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                    .unwrap_or(false);
                let target_node = edge_mut
                    .targets_ro()
                    .get(0)
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node);
                (is_self_loop, inside_loop, target_node)
            };

            let is_inside_self_loop = is_self_loop && inside_self_loops_enabled && inside_loop;

            if is_self_loop && is_inside_self_loop {
                input_port_vote += 1;
            } else if is_self_loop && !is_inside_self_loop {
                output_port_vote += 1;
            } else if let Some(target_node) = target_node {
                let parent = target_node.borrow().parent();
                if parent.as_ref().is_some_and(|p| Rc::ptr_eq(p, &elkgraph))
                    || Rc::ptr_eq(&target_node, &elkgraph)
                {
                    input_port_vote += 1;
                } else {
                    output_port_vote += 1;
                }
            } else {
                output_port_vote += 1;
            }
        }

        let incoming_edges = {
            let mut port_mut = elkport.borrow_mut();
            port_mut
                .connectable()
                .incoming_edges()
                .iter()
                .collect::<Vec<_>>()
        };
        for edge in incoming_edges {
            let (is_self_loop, inside_loop, source_node) = {
                let mut edge_mut = edge.borrow_mut();
                let is_self_loop = edge_mut.is_selfloop();
                let inside_loop = edge_mut
                    .element()
                    .properties_mut()
                    .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                    .unwrap_or(false);
                let source_node = edge_mut
                    .sources_ro()
                    .get(0)
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node);
                (is_self_loop, inside_loop, source_node)
            };

            let is_inside_self_loop = is_self_loop && inside_self_loops_enabled && inside_loop;

            if is_self_loop && is_inside_self_loop {
                output_port_vote += 1;
            } else if is_self_loop && !is_inside_self_loop {
                input_port_vote += 1;
            } else if let Some(source_node) = source_node {
                let parent = source_node.borrow().parent();
                if parent.as_ref().is_some_and(|p| Rc::ptr_eq(p, &elkgraph))
                    || Rc::ptr_eq(&source_node, &elkgraph)
                {
                    output_port_vote += 1;
                } else {
                    input_port_vote += 1;
                }
            } else {
                input_port_vote += 1;
            }
        }

        output_port_vote - input_port_vote
    }

    fn is_connected_to_external_nodes(&self, elkport: &ElkPortRef) -> bool {
        let parent = elkport
            .borrow()
            .parent()
            .expect("port must have a parent node");

        let outgoing_edges = {
            let mut port_mut = elkport.borrow_mut();
            port_mut
                .connectable()
                .outgoing_edges()
                .iter()
                .collect::<Vec<_>>()
        };
        for edge in outgoing_edges {
            let target_node = edge
                .borrow()
                .targets_ro()
                .get(0)
                .as_ref()
                .and_then(ElkGraphUtil::connectable_shape_to_node);
            if let Some(target_node) = target_node {
                if !ElkGraphUtil::is_descendant(&target_node, &parent) {
                    return true;
                }
            }
        }

        let incoming_edges = {
            let mut port_mut = elkport.borrow_mut();
            port_mut
                .connectable()
                .incoming_edges()
                .iter()
                .collect::<Vec<_>>()
        };
        for edge in incoming_edges {
            let source_node = edge
                .borrow()
                .sources_ro()
                .get(0)
                .as_ref()
                .and_then(ElkGraphUtil::connectable_shape_to_node);
            if let Some(source_node) = source_node {
                if !ElkGraphUtil::is_descendant(&source_node, &parent) {
                    return true;
                }
            }
        }

        false
    }

    fn set_element_model_order_for_node(&self, node: &ElkNodeRef, model_order: i32) {
        let mut node_mut = node.borrow_mut();
        node_mut
            .connectable()
            .shape()
            .graph_element()
            .properties_mut()
            .set_property(InternalProperties::MODEL_ORDER, Some(model_order));
    }

    fn set_element_model_order_for_edge(&self, edge: &ElkEdgeRef, model_order: i32) {
        let mut edge_mut = edge.borrow_mut();
        edge_mut
            .element()
            .properties_mut()
            .set_property(InternalProperties::MODEL_ORDER, Some(model_order));
    }

    fn set_element_model_order_for_port(&self, port: &ElkPortRef, model_order: i32) {
        let mut port_mut = port.borrow_mut();
        port_mut
            .connectable()
            .shape()
            .graph_element()
            .properties_mut()
            .set_property(InternalProperties::MODEL_ORDER, Some(model_order));
    }

    fn needs_model_order_based_on_parent(&self, elkgraph: &ElkNodeRef) -> bool {
        let cycle_breaking = self
            .graph_property(elkgraph, LayeredOptions::CYCLE_BREAKING_STRATEGY)
            .unwrap_or_default();
        let model_order_cycle_breaking = matches!(
            cycle_breaking,
            CycleBreakingStrategy::ModelOrder
                | CycleBreakingStrategy::BfsNodeOrder
                | CycleBreakingStrategy::DfsNodeOrder
                | CycleBreakingStrategy::GreedyModelOrder
                | CycleBreakingStrategy::SccConnectivity
                | CycleBreakingStrategy::SccNodeType
        );

        let layering_strategy = self
            .graph_property(elkgraph, LayeredOptions::LAYERING_STRATEGY)
            .unwrap_or_default();
        let node_promotion_strategy = self
            .graph_property(elkgraph, LayeredOptions::LAYERING_NODE_PROMOTION_STRATEGY)
            .unwrap_or_default();
        let model_order_layering = matches!(
            layering_strategy,
            LayeringStrategy::BfModelOrder | LayeringStrategy::DfModelOrder
        ) || matches!(
            node_promotion_strategy,
            NodePromotionStrategy::ModelOrderLeftToRight
                | NodePromotionStrategy::ModelOrderRightToLeft
        );

        let ordering_strategy = self
            .graph_property(elkgraph, LayeredOptions::CONSIDER_MODEL_ORDER_STRATEGY)
            .unwrap_or(OrderingStrategy::None);
        let force_node_model_order = self
            .graph_property(
                elkgraph,
                LayeredOptions::CROSSING_MINIMIZATION_FORCE_NODE_MODEL_ORDER,
            )
            .unwrap_or(false);
        let component_ordering = self
            .graph_property(elkgraph, LayeredOptions::CONSIDER_MODEL_ORDER_COMPONENTS)
            .unwrap_or(ComponentOrderingStrategy::None);
        let node_influence = self
            .graph_property(
                elkgraph,
                LayeredOptions::CONSIDER_MODEL_ORDER_CROSSING_COUNTER_NODE_INFLUENCE,
            )
            .unwrap_or(0.0);
        let port_influence = self
            .graph_property(
                elkgraph,
                LayeredOptions::CONSIDER_MODEL_ORDER_CROSSING_COUNTER_PORT_INFLUENCE,
            )
            .unwrap_or(0.0);
        let model_order_crossing_minimization = ordering_strategy != OrderingStrategy::None
            || force_node_model_order
            || component_ordering != ComponentOrderingStrategy::None
            || node_influence != 0.0
            || port_influence != 0.0;

        model_order_cycle_breaking || model_order_layering || model_order_crossing_minimization
    }

    fn has_inside_self_loop_edge(&self, node: &ElkNodeRef) -> bool {
        if !self
            .graph_property(node, CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE)
            .unwrap_or(false)
        {
            return false;
        }

        for edge in ElkGraphUtil::all_outgoing_edges(node) {
            let mut edge_mut = edge.borrow_mut();
            let is_self_loop = edge_mut.is_selfloop();
            if !is_self_loop {
                continue;
            }
            let inside = edge_mut
                .element()
                .properties_mut()
                .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                .unwrap_or(false);
            if inside {
                return true;
            }
        }
        false
    }

    fn graph_property<T: Clone + Send + Sync + 'static>(
        &self,
        element: &impl GraphPropertyOwner,
        property: &org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property<T>,
    ) -> Option<T> {
        element.with_graph_properties(|props| props.get_property(property))
    }

    fn has_graph_property<T: Clone + Send + Sync + 'static>(
        &self,
        element: &impl GraphPropertyOwner,
        property: &org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property<T>,
    ) -> bool {
        element.with_graph_properties(|props| props.has_property(property))
    }
}

trait GraphPropertyOwner {
    fn with_graph_properties<R>(&self, f: impl FnOnce(&MapPropertyHolder) -> R) -> R;
}

/// The transformed end point of an edge.
enum EdgeEnd {
    /// The port that the end point shape was transformed into.
    Port(LPortRef),
    /// The node of an end point without a transformed port. The edge gets a new port there.
    Node(LNodeRef),
}

/// Whether the port constraints of the node fix the sides of its ports.
/// Java `checkEdgeValidity`: an edge has exactly one source and one target.
fn check_edge_validity(elkedge: &ElkEdgeRef) {
    let (source_count, target_count) = {
        let edge_ref = elkedge.borrow();
        (edge_ref.sources_ro().len(), edge_ref.targets_ro().len())
    };
    if source_count == 0 {
        panic!("org.eclipse.elk.core.UnsupportedGraphException: Edges must have a source.");
    } else if target_count == 0 {
        panic!("org.eclipse.elk.core.UnsupportedGraphException: Edges must have a target.");
    } else if source_count > 1 || target_count > 1 {
        panic!("org.eclipse.elk.core.UnsupportedGraphException: Hyperedges are not supported.");
    }
}

/// The argument check of Java `ElkGraphUtil.getSourceNode` and `getTargetNode`, which
/// `importFlatGraph` calls for every edge before it looks at anything else of the edge.
/// Java ends with an `IllegalArgumentException` that has this message.
fn check_simple_edge(elkedge: &ElkEdgeRef) {
    let edge_ref = elkedge.borrow();
    if edge_ref.sources_ro().len() != 1 || edge_ref.targets_ro().len() != 1 {
        panic!("Passed edge is not 'simple'.");
    }
}

fn has_fixed_port_sides(node: &LNodeRef) -> bool {
    node.lock()
        .get_property(LayeredOptions::PORT_CONSTRAINTS)
        .unwrap_or(PortConstraints::Undefined)
        .is_side_fixed()
}

impl GraphPropertyOwner for ElkNodeRef {
    fn with_graph_properties<R>(&self, f: impl FnOnce(&MapPropertyHolder) -> R) -> R {
        let mut node_mut = self.borrow_mut();
        let props = node_mut.connectable().shape().graph_element().properties();
        f(props)
    }
}

impl GraphPropertyOwner for ElkPortRef {
    fn with_graph_properties<R>(&self, f: impl FnOnce(&MapPropertyHolder) -> R) -> R {
        let mut port_mut = self.borrow_mut();
        let props = port_mut.connectable().shape().graph_element().properties();
        f(props)
    }
}

/// Java `ElkGraphTransformer.getIdentifier` for a node: its identifier after the identifiers of
/// its ancestors, as far up as each ancestor has one. `None` if the node has no identifier.
fn node_identifier_path(node: &ElkNodeRef) -> Option<String> {
    let (identifier, parent) = {
        let mut node_mut = node.borrow_mut();
        let parent = node_mut.parent();
        let identifier = node_mut
            .connectable()
            .shape()
            .graph_element()
            .identifier()
            .filter(|id| !id.is_empty())?
            .to_owned();
        (identifier, parent)
    };
    Some(with_ancestor_identifiers(identifier, parent))
}

/// Java `ElkGraphTransformer.getIdentifier` for a port, like `node_identifier_path`.
fn port_identifier_path(port: &ElkPortRef) -> Option<String> {
    let (identifier, parent) = {
        let mut port_mut = port.borrow_mut();
        let parent = port_mut.parent();
        let identifier = port_mut
            .connectable()
            .shape()
            .graph_element()
            .identifier()
            .filter(|id| !id.is_empty())?
            .to_owned();
        (identifier, parent)
    };
    Some(with_ancestor_identifiers(identifier, parent))
}

/// Puts the identifiers of `parent` and its ancestors in front of `path`, separated by dots,
/// until an ancestor without an identifier.
fn with_ancestor_identifiers(mut path: String, mut parent: Option<ElkNodeRef>) -> String {
    while let Some(node) = parent {
        let mut node_mut = node.borrow_mut();
        let Some(identifier) = node_mut
            .connectable()
            .shape()
            .graph_element()
            .identifier()
            .filter(|id| !id.is_empty())
        else {
            break;
        };
        path.insert(0, '.');
        path.insert_str(0, identifier);
        parent = node_mut.parent();
    }
    path
}

/// Java `ElkEdgeImpl.toString()`: `ElkEdge "e0" ElkNode "n0" (0.0,0.0 | 10.0,10.0) -> ...`,
/// with the sources and the targets in brackets for an edge with more than one of either.
fn java_edge_string(
    elkedge: &ElkEdgeRef,
    sources: &[ElkConnectableShapeRef],
    targets: &[ElkConnectableShapeRef],
) -> String {
    let mut out = String::from("ElkEdge");
    {
        let mut edge_mut = elkedge.borrow_mut();
        push_java_name(&mut out, edge_mut.element());
    }
    let hyperedge = sources.len() > 1 || targets.len() > 1;
    let join = |shapes: &[ElkConnectableShapeRef]| {
        shapes
            .iter()
            .map(java_shape_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    if hyperedge {
        out.push_str(" [");
    } else {
        out.push(' ');
    }
    out.push_str(&join(sources));
    if hyperedge {
        out.push(']');
    }
    out.push_str(" -> ");
    if hyperedge {
        out.push('[');
    }
    out.push_str(&join(targets));
    if hyperedge {
        out.push(']');
    }
    out
}

/// Java `ElkNodeImpl.toString()` and `ElkPortImpl.toString()`:
/// `ElkNode "n0" (x,y | width,height)`.
fn java_shape_string(shape: &ElkConnectableShapeRef) -> String {
    fn describe(kind: &str, shape: &mut ElkShape) -> String {
        let mut out = String::from(kind);
        push_java_name(&mut out, shape.graph_element());
        out.push_str(&format!(
            " ({},{} | {},{})",
            java_double_to_string(shape.x()),
            java_double_to_string(shape.y()),
            java_double_to_string(shape.width()),
            java_double_to_string(shape.height())
        ));
        out
    }
    match shape {
        ElkConnectableShapeRef::Node(node) => {
            describe("ElkNode", node.borrow_mut().connectable().shape())
        }
        ElkConnectableShapeRef::Port(port) => {
            describe("ElkPort", port.borrow_mut().connectable().shape())
        }
    }
}

/// Appends ` "identifier"`, or ` "text"` of the first label for an element without an
/// identifier, like the `toString()` methods of the ELK graph.
fn push_java_name(out: &mut String, element: &mut ElkGraphElement) {
    let name = match element.identifier().filter(|id| !id.is_empty()) {
        Some(id) => Some(id.to_owned()),
        None => element
            .labels()
            .iter()
            .next()
            .map(|label| label.borrow().text().to_owned())
            .filter(|text| !text.is_empty()),
    };
    if let Some(name) = name {
        out.push_str(" \"");
        out.push_str(&name);
        out.push('"');
    }
}
