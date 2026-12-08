use std::cmp::Ordering;
use std::rc::Rc;

use org_eclipse_elk_core::org::eclipse::elk::core::math::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::options::direction::Direction;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IGraphElementVisitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{
    ElkConnectableShapeRef, ElkEdgeRef, ElkGraphElementRef, ElkNodeRef,
};

use crate::org::eclipse::elk::alg::layered::options::{
    CrossingMinimizationStrategy, CycleBreakingStrategy, LayerConstraint, LayeredOptions,
    LayeringStrategy, OrderingStrategy,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

/// Graph visitor which visits the root node and sets interactive options and pseudo coordinates
/// for the layered algorithm.
#[derive(Default)]
pub struct InteractiveLayeredGraphVisitor;

impl InteractiveLayeredGraphVisitor {
    pub const PSEUDO_POSITION_SPACING: i32 = i32::MAX;
    pub const LAST_LAYER_INDEX: i32 = i32::MAX;

    pub fn new() -> Self {
        InteractiveLayeredGraphVisitor
    }

    pub fn visit_node(&self, root: &ElkNodeRef) {
        self.set_interactive_options_and_pseudo_positions(root);
    }

    fn set_interactive_options_and_pseudo_positions(&self, root: &ElkNodeRef) {
        let children = collect_children(root);
        if children.is_empty() {
            return;
        }
        let algorithm = get_prop(root, CoreOptions::ALGORITHM);
        let is_layered = algorithm
            .as_deref()
            .map(|alg| LayeredOptions::ALGORITHM_ID.ends_with(alg))
            .unwrap_or(true);
        if !is_layered {
            return;
        }

        for node in &children {
            if has_prop(node, LayeredOptions::LAYERING_LAYER_CONSTRAINT) {
                let constraint = get_prop(node, LayeredOptions::LAYERING_LAYER_CONSTRAINT)
                    .unwrap_or(LayerConstraint::None);
                set_prop(
                    node,
                    LayeredOptions::LAYERING_LAYER_CONSTRAINT,
                    Some(LayerConstraint::None),
                );
                match constraint {
                    LayerConstraint::First
                        if !has_prop(node, LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT) =>
                    {
                        set_prop(
                            node,
                            LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT,
                            Some(0),
                        );
                    }
                    LayerConstraint::Last
                        if !has_prop(node, LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT) =>
                    {
                        set_prop(
                            node,
                            LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT,
                            Some(Self::LAST_LAYER_INDEX),
                        );
                    }
                    _ => {}
                }
            }
            self.set_coordinates(root);
            self.set_interactive_strategies(root);
        }
    }

    fn set_coordinates(&self, root: &ElkNodeRef) {
        let children = collect_children(root);
        let layers = self.calc_layer_nodes(&children);
        let direction = get_prop(root, LayeredOptions::DIRECTION).unwrap_or(Direction::Undefined);
        self.set_coordinate_in_layout_direction(&layers, direction);
        let mut layer_id = 0i32;
        for layer in &layers {
            if !layer.is_empty() {
                self.set_coordinates_orthogonal_to_layout_direction(layer, layer_id, direction);
                layer_id += 1;
            }
        }
    }

    fn calc_layer_nodes(&self, nodes: &[ElkNodeRef]) -> Vec<Vec<ElkNodeRef>> {
        let mut nodes_without_c = Vec::new();
        let mut nodes_with_layer_constraint = Vec::new();
        let mut nodes_with_rc = Vec::new();
        let mut nodes_with_rc_and_lc = Vec::new();

        for node in nodes {
            let has_lc = has_prop(node, LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT);
            let has_rc = has_prop(node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF)
                || has_prop(node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF);
            if has_lc && has_rc {
                nodes_with_rc_and_lc.push(node.clone());
            } else if has_lc {
                nodes_with_layer_constraint.push(node.clone());
            } else if has_rc {
                nodes_with_rc.push(node.clone());
            } else {
                nodes_without_c.push(node.clone());
            }
        }

        self.update_lists_for_layer_assignment(
            &mut nodes_with_rc_and_lc,
            nodes,
            &mut nodes_with_layer_constraint,
            &mut nodes_with_rc,
            &mut nodes_without_c,
        );

        let nodes_with_rc = self.sort_rc_nodes(nodes_with_rc, nodes, &mut nodes_without_c);

        let mut layer_nodes = self.initial_layers(&mut nodes_without_c);
        let diff = self.assign_layers_to_nodes_with_property(
            &mut nodes_with_layer_constraint,
            &mut layer_nodes,
        );
        self.assign_layers_to_nodes_with_rc(&nodes_with_rc, &mut layer_nodes, nodes, diff);

        layer_nodes
    }

    fn update_lists_for_layer_assignment(
        &self,
        nodes_with_rc_and_lc: &mut Vec<ElkNodeRef>,
        nodes: &[ElkNodeRef],
        nodes_with_layer_constraint: &mut Vec<ElkNodeRef>,
        nodes_with_rc: &mut Vec<ElkNodeRef>,
        nodes_without_c: &mut Vec<ElkNodeRef>,
    ) {
        let mut i = 0;
        while i < nodes_with_rc_and_lc.len() {
            let node = nodes_with_rc_and_lc[i].clone();
            nodes_with_layer_constraint.push(node.clone());
            let mut targets = Vec::new();
            if has_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF) {
                if let Some(id) = get_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF) {
                    if let Some(target) = get_elk_node(nodes, &id) {
                        targets.push(target);
                    }
                }
            }
            if has_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF) {
                if let Some(id) = get_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF) {
                    if let Some(target) = get_elk_node(nodes, &id) {
                        targets.push(target);
                    }
                }
            }

            let val = get_prop(&node, LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT).unwrap_or(0);
            for target in targets {
                if !has_prop(&target, LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT) {
                    set_prop(
                        &target,
                        LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT,
                        Some(val),
                    );
                    if !contains_node(nodes_with_rc, &target) {
                        nodes_with_layer_constraint.push(target.clone());
                        remove_node(nodes_without_c, &target);
                    } else {
                        nodes_with_rc_and_lc.push(target.clone());
                        remove_node(nodes_with_rc, &target);
                    }
                }
            }
            i += 1;
        }
    }

    fn assign_layers_to_nodes_with_rc(
        &self,
        nodes_with_rc: &[ElkNodeRef],
        layering: &mut Vec<Vec<ElkNodeRef>>,
        all_nodes: &[ElkNodeRef],
        diff: i32,
    ) {
        for node in nodes_with_rc {
            let succ_name = get_prop(node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF);
            let pred_name = get_prop(node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF);
            let succ_node = succ_name.as_deref().and_then(|id| get_elk_node(all_nodes, id));
            let pred_node = pred_name.as_deref().and_then(|id| get_elk_node(all_nodes, id));

            if let (Some(succ_node), Some(pred_node)) = (&succ_node, &pred_node) {
                let chain = self.get_chain_by_all_nodes(node, all_nodes);
                let succ_val = get_layer_choice_or_id(succ_node);
                let pred_val = get_layer_choice_or_id(pred_node);
                let val = succ_val.max(pred_val);

                for n in chain {
                    let old_val = get_prop(&n, LayeredOptions::LAYERING_LAYER_ID).unwrap_or(-1);
                    if old_val != val {
                        set_prop(&n, LayeredOptions::LAYERING_LAYER_ID, Some(val));
                        if val >= 0 && (val as usize) < layering.len() {
                            self.shift_other_nodes(&n, val as usize, layering, true);
                            self.shift_other_nodes(&n, val as usize, layering, false);
                        }
                    }
                    if old_val >= 0 && (old_val as usize) < layering.len() {
                        remove_node(&mut layering[old_val as usize], &n);
                    }
                    if val >= 0 && (val as usize) < layering.len() {
                        layering[val as usize].push(n);
                    }
                }
            } else {
                let succ_val = succ_node
                    .as_ref()
                    .map(get_layer_choice_or_id)
                    .unwrap_or(-1);
                let pred_val = pred_node
                    .as_ref()
                    .map(get_layer_choice_or_id)
                    .unwrap_or(-1);
                let val = succ_val.max(pred_val) - diff;
                set_prop(node, LayeredOptions::LAYERING_LAYER_ID, Some(val));
                if val >= 0 && (val as usize) < layering.len() {
                    self.shift_other_nodes(node, val as usize, layering, true);
                    self.shift_other_nodes(node, val as usize, layering, false);
                    layering[val as usize].push(node.clone());
                }
            }
        }
    }

    fn assign_layers_to_nodes_with_property(
        &self,
        nodes_with_layer_constraint: &mut [ElkNodeRef],
        layering: &mut Vec<Vec<ElkNodeRef>>,
    ) -> i32 {
        nodes_with_layer_constraint.sort_by_key(|n| {
            get_prop(n, LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT).unwrap_or(-1)
        });

        let mut diff = 0i32;
        for node in nodes_with_layer_constraint.iter() {
            let desired =
                get_prop(node, LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT).unwrap_or(-1);
            let current_layer = desired.saturating_sub(diff);
            if current_layer >= 0 && (current_layer as usize) < layering.len() {
                let layer_idx = current_layer as usize;
                self.shift_other_nodes(node, layer_idx, layering, true);
                self.shift_other_nodes(node, layer_idx, layering, false);
                layering[layer_idx].push(node.clone());
            } else if current_layer == -1 {
                layering.insert(0, vec![node.clone()]);
            } else {
                diff = diff.saturating_add(current_layer.saturating_sub(layering.len() as i32));
                layering.push(vec![node.clone()]);
            }
        }
        diff
    }

    fn shift_other_nodes(
        &self,
        moved_node: &ElkNodeRef,
        layer: usize,
        layer_nodes: &mut Vec<Vec<ElkNodeRef>>,
        incoming: bool,
    ) {
        let Some(root) = moved_node.borrow().parent() else {
            return;
        };
        let contained_edges: Vec<ElkEdgeRef> = {
            let mut root_mut = root.borrow_mut();
            root_mut.contained_edges().iter().cloned().collect()
        };

        let mut edges = Vec::new();
        for edge in contained_edges {
            let endpoints: Vec<ElkConnectableShapeRef> = {
                let edge_ref = edge.borrow();
                if incoming {
                    edge_ref.targets_ro().iter().collect()
                } else {
                    edge_ref.sources_ro().iter().collect()
                }
            };
            for endpoint in endpoints {
                if let Some(endpoint_node) = ElkGraphUtil::connectable_shape_to_node(&endpoint) {
                    if Rc::ptr_eq(&endpoint_node, moved_node) {
                        edges.push(edge.clone());
                    }
                }
            }
        }

        for edge in edges {
            let connected_node = {
                let edge_ref = edge.borrow();
                let first = if incoming {
                    edge_ref.sources_ro().get(0)
                } else {
                    edge_ref.targets_ro().get(0)
                };
                first
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node)
            };
            let Some(node) = connected_node else {
                continue;
            };
            if contains_node(&layer_nodes[layer], &node) {
                remove_node(&mut layer_nodes[layer], &node);
                set_prop(&node, LayeredOptions::LAYERING_LAYER_ID, Some((layer + 1) as i32));
                if layer + 1 < layer_nodes.len() {
                    layer_nodes[layer + 1].push(node.clone());
                    ensure_sufficient_stack(|| {
                        self.shift_other_nodes(&node, layer + 1, layer_nodes, false)
                    });
                    ensure_sufficient_stack(|| {
                        self.shift_other_nodes(&node, layer + 1, layer_nodes, true)
                    });
                } else {
                    layer_nodes.push(vec![node]);
                }
            }
        }
    }

    fn initial_layers(&self, nodes: &mut [ElkNodeRef]) -> Vec<Vec<ElkNodeRef>> {
        nodes.sort_by_key(|n| get_prop(n, LayeredOptions::LAYERING_LAYER_ID).unwrap_or(-1));

        let mut layer_nodes: Vec<Vec<ElkNodeRef>> = Vec::new();
        let mut nodes_of_layer: Vec<ElkNodeRef> = Vec::new();
        let mut layer_id = 0i32;
        let mut current_layer = -1i32;

        for node in nodes.iter() {
            let layer = get_prop(node, LayeredOptions::LAYERING_LAYER_ID).unwrap_or(-1);
            if layer > current_layer {
                if !nodes_of_layer.is_empty() {
                    layer_nodes.push(nodes_of_layer);
                    layer_id += 1;
                }
                nodes_of_layer = Vec::new();
                current_layer = layer;
            }
            if !has_prop(node, LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT) {
                set_prop(node, LayeredOptions::LAYERING_LAYER_ID, Some(layer_id));
                nodes_of_layer.push(node.clone());
            }
        }
        if !nodes_of_layer.is_empty() {
            layer_nodes.push(nodes_of_layer);
        }
        layer_nodes
    }

    fn set_coordinate_in_layout_direction(&self, layers: &[Vec<ElkNodeRef>], direction: Direction) {
        let spacing = Self::PSEUDO_POSITION_SPACING as f64;
        let mut position = 0.0_f64;
        let mut next_position = 0.0_f64;

        for nodes_of_layer in layers {
            for node in nodes_of_layer {
                let mut node_mut = node.borrow_mut();
                let shape = node_mut.connectable().shape();
                match direction {
                    Direction::Undefined | Direction::Right => {
                        shape.set_x(position);
                        if position + shape.width() / 2.0 >= next_position {
                            next_position = shape.x() + shape.width() + spacing;
                        }
                    }
                    Direction::Left => {
                        shape.set_x(position);
                        if shape.x() <= next_position {
                            next_position = shape.x() - spacing;
                        }
                    }
                    Direction::Down => {
                        shape.set_y(position);
                        if position + shape.height() >= next_position {
                            next_position = shape.y() + shape.height() + spacing;
                        }
                    }
                    Direction::Up => {
                        shape.set_y(position);
                        if shape.y() <= next_position {
                            next_position = shape.y() - spacing;
                        }
                    }
                }
            }
            position = next_position;
        }
    }

    fn set_coordinates_orthogonal_to_layout_direction(
        &self,
        nodes_of_layer: &[ElkNodeRef],
        layer_id: i32,
        direction: Direction,
    ) {
        // A relative constraint whose target is not in this layer cannot be met, for example
        // because the target is connected to the node by an edge and was shifted to the next layer.
        // Ignore it, so that the node is placed like a node without that constraint instead of
        // being left out of the layer's order.
        for node in nodes_of_layer {
            remove_constraint_to_other_layer(
                node,
                LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF,
                nodes_of_layer,
            );
            remove_constraint_to_other_layer(
                node,
                LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF,
                nodes_of_layer,
            );
        }

        let all_nodes: Vec<ElkNodeRef> = nodes_of_layer.to_vec();
        let mut nodes_without_c: Vec<ElkNodeRef> = Vec::new();
        let mut nodes_with_pc_and_rc: Vec<ElkNodeRef> = Vec::new();
        let mut nodes_with_pc: Vec<ElkNodeRef> = Vec::new();
        let mut nodes_with_one_rc: Vec<ElkNodeRef> = Vec::new();
        let mut nodes_with_both_rc: Vec<ElkNodeRef> = Vec::new();

        for node in nodes_of_layer {
            let has_pc = has_prop(
                node,
                LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
            );
            let has_pred = has_prop(node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF);
            let has_succ = has_prop(node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF);
            if has_pc && (has_pred || has_succ) {
                nodes_with_pc_and_rc.push(node.clone());
            } else if has_pc {
                nodes_with_pc.push(node.clone());
            } else if has_pred && has_succ {
                nodes_with_both_rc.push(node.clone());
            } else if has_pred || has_succ {
                nodes_with_one_rc.push(node.clone());
            } else {
                nodes_without_c.push(node.clone());
            }
        }

        nodes_with_pc.sort_by_key(|n| {
            get_prop(n, LayeredOptions::CROSSING_MINIMIZATION_POSITION_ID).unwrap_or(-1)
        });

        let mut n_idx = 0;
        while n_idx < nodes_with_both_rc.len() {
            let node = nodes_with_both_rc[n_idx].clone();
            let t = get_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF);
            let target = t.as_deref().and_then(|id| get_elk_node(&all_nodes, id));
            set_prop::<String>(
                &node,
                LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF,
                None,
            );
            if let Some(target) = target {
                if has_prop(
                    &target,
                    LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
                ) {
                    let pos_cos_target = get_prop(
                        &target,
                        LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
                    )
                    .unwrap_or(0);
                    set_prop(
                        &node,
                        LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
                        Some(pos_cos_target - 1),
                    );
                    nodes_with_pc_and_rc.push(node);
                } else {
                    let node_id = node_identifier(&node);
                    set_prop(
                        &target,
                        LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF,
                        node_id,
                    );
                    nodes_with_one_rc.push(node);
                    if !has_prop(
                        &target,
                        LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF,
                    ) {
                        remove_node(&mut nodes_without_c, &target);
                        nodes_with_one_rc.push(target);
                    } else {
                        remove_node(&mut nodes_with_one_rc, &target);
                        nodes_with_both_rc.insert(n_idx + 1, target);
                    }
                }
            }
            n_idx += 1;
        }

        self.handle_nodes_with_pc_and_rc(
            &all_nodes,
            &mut nodes_without_c,
            &mut nodes_with_one_rc,
            &mut nodes_with_pc,
            &mut nodes_with_pc_and_rc,
        );

        let nodes_with_one_rc =
            self.sort_rc_nodes(nodes_with_one_rc, &all_nodes, &mut nodes_without_c);
        self.sort_nodes_in_layer(&mut nodes_with_pc, &mut nodes_without_c, direction);

        for node in nodes_with_one_rc {
            let mut targets: [Option<ElkNodeRef>; 2] = [None, None];
            if has_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF) {
                if let Some(id) =
                    get_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF)
                {
                    targets[0] = get_elk_node(&all_nodes, &id);
                }
            } else if let Some(id) =
                get_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF)
            {
                targets[1] = get_elk_node(&all_nodes, &id);
            }

            for (t, target_opt) in targets.into_iter().enumerate() {
                if let Some(target) = target_opt {
                    if !has_prop(
                        &target,
                        LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
                    ) {
                        if let Some(pos) = index_of_node(&nodes_without_c, &target) {
                            let index = if t == 0 { pos } else { pos + 1 };
                            nodes_without_c.insert(index, node.clone());
                        }
                    } else {
                        let val = get_prop(
                            &target,
                            LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
                        )
                        .unwrap_or(0);
                        let value = if t == 0 { val - 1 } else { val + 1 };
                        let node_prop = if t == 0 {
                            LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF
                        } else {
                            LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF
                        };
                        set_prop(
                            &node,
                            LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
                            Some(value),
                        );
                        set_prop::<String>(&node, node_prop, None);
                        nodes_with_pc.push(node.clone());
                    }
                }
            }
        }

        nodes_with_pc.sort_by_key(|n| {
            get_prop(
                n,
                LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
            )
            .unwrap_or(-1)
        });

        for node in nodes_with_pc {
            let pos = get_prop(
                &node,
                LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
            )
            .unwrap_or(0);
            if pos >= 0 && (pos as usize) < nodes_without_c.len() {
                let pos = pos as usize;
                if pos > 0 {
                    self.swap_nodes(&mut nodes_without_c, pos);
                }
                nodes_without_c.insert(pos, node);
            } else {
                nodes_without_c.push(node);
            }
        }

        if nodes_without_c.is_empty() {
            return;
        }

        let spacing = Self::PSEUDO_POSITION_SPACING as f64;
        match direction {
            Direction::Undefined | Direction::Right | Direction::Left => {
                let mut y_pos = node_y(&nodes_without_c[0]);
                for node in &nodes_without_c {
                    let (x, height) = {
                        let mut node_mut = node.borrow_mut();
                        let shape = node_mut.connectable().shape();
                        (shape.x(), shape.height())
                    };
                    set_prop(
                        node,
                        LayeredOptions::POSITION,
                        Some(KVector::with_values(x, y_pos)),
                    );
                    y_pos += height + spacing;
                }
            }
            Direction::Down | Direction::Up => {
                let mut x_pos = node_x(&nodes_without_c[0])
                    + 2.0 * (layer_id as f64) * spacing;
                for node in &nodes_without_c {
                    let (y, width) = {
                        let mut node_mut = node.borrow_mut();
                        let shape = node_mut.connectable().shape();
                        (shape.y(), shape.width())
                    };
                    set_prop(
                        node,
                        LayeredOptions::POSITION,
                        Some(KVector::with_values(x_pos, y)),
                    );
                    x_pos += width + spacing;
                }
            }
        }
    }

    fn handle_nodes_with_pc_and_rc(
        &self,
        all_nodes: &[ElkNodeRef],
        nodes: &mut Vec<ElkNodeRef>,
        nodes_with_rc: &mut Vec<ElkNodeRef>,
        nodes_with_position_constraint: &mut Vec<ElkNodeRef>,
        nodes_with_pc_and_rc: &mut Vec<ElkNodeRef>,
    ) {
        let mut i = 0;
        while i < nodes_with_pc_and_rc.len() {
            let node = nodes_with_pc_and_rc[i].clone();
            nodes_with_position_constraint.push(node.clone());

            let mut targets = Vec::new();
            let mut vals = Vec::new();
            let val = get_prop(
                &node,
                LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
            )
            .unwrap_or(0);

            if has_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF) {
                if let Some(id) =
                    get_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF)
                {
                    if let Some(target) = get_elk_node(all_nodes, &id) {
                        targets.push(target);
                        vals.push(val + 1);
                    }
                }
                set_prop::<String>(
                    &node,
                    LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF,
                    None,
                );
            }
            if has_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF) {
                if let Some(id) =
                    get_prop(&node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF)
                {
                    if let Some(target) = get_elk_node(all_nodes, &id) {
                        targets.push(target);
                        vals.push(val - 1);
                    }
                }
                set_prop::<String>(
                    &node,
                    LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF,
                    None,
                );
            }

            for (target, target_val) in targets.into_iter().zip(vals) {
                if !contains_node(nodes_with_position_constraint, &target) {
                    set_prop(
                        &target,
                        LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
                        Some(target_val),
                    );
                    if !contains_node(nodes_with_rc, &target) {
                        nodes_with_position_constraint.push(target.clone());
                        remove_node(nodes, &target);
                    } else {
                        nodes_with_pc_and_rc.push(target.clone());
                        remove_node(nodes_with_rc, &target);
                    }
                }
            }
            i += 1;
        }
    }

    fn swap_nodes(&self, nodes: &mut Vec<ElkNodeRef>, position: usize) {
        let pred = nodes[position - 1].clone();
        let succ = nodes[position].clone();

        let chain = self.get_chain_by_layer_nodes(&pred, nodes);
        if let Some(count) = index_of_node(&chain, &succ) {
            let mut end = position + (chain.len() - count);
            let mut swap_nodes = Vec::new();
            let mut i = 0;
            while i < count {
                if end >= nodes.len() {
                    break;
                }
                let current_node = nodes[end].clone();
                let current_chain = self.get_chain_by_layer_nodes(&current_node, nodes);
                if current_chain.len() + i <= count {
                    for c in &current_chain {
                        remove_node(nodes, c);
                    }
                    let chain_len = current_chain.len();
                    swap_nodes.extend(current_chain);
                    i += chain_len;
                } else {
                    end += current_chain.len();
                    i += 1;
                }
            }
            let insert_at = position - count;
            for (offset, node) in swap_nodes.into_iter().enumerate() {
                nodes.insert(insert_at + offset, node);
            }
        }
    }

    fn sort_rc_nodes(
        &self,
        mut nodes_with_rc: Vec<ElkNodeRef>,
        all_nodes: &[ElkNodeRef],
        nodes_without_c: &mut Vec<ElkNodeRef>,
    ) -> Vec<ElkNodeRef> {
        let mut nodes = Vec::new();
        while !nodes_with_rc.is_empty() {
            let mut circle = true;
            let mut i = 0;
            while i < nodes_with_rc.len() {
                let cur = nodes_with_rc[i].clone();
                let target = if has_prop(&cur, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF) {
                    get_prop(&cur, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF)
                        .as_deref()
                        .and_then(|id| get_elk_node(all_nodes, id))
                } else {
                    get_prop(&cur, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF)
                        .as_deref()
                        .and_then(|id| get_elk_node(all_nodes, id))
                };

                let target_in_rc = target
                    .as_ref()
                    .map(|t| contains_node(&nodes_with_rc, t))
                    .unwrap_or(false);
                if !target_in_rc {
                    nodes.push(cur);
                    nodes_with_rc.remove(i);
                    circle = false;
                } else {
                    i += 1;
                }
            }

            if circle {
                let cur = nodes_with_rc.remove(0);
                if has_prop(&cur, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF) {
                    set_prop::<String>(
                        &cur,
                        LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF,
                        None,
                    );
                } else {
                    set_prop::<String>(
                        &cur,
                        LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF,
                        None,
                    );
                }
                nodes_without_c.push(cur);
            }
        }
        nodes
    }

    fn sort_nodes_in_layer(
        &self,
        nodes_with_position_constraint: &mut [ElkNodeRef],
        nodes: &mut [ElkNodeRef],
        direction: Direction,
    ) {
        nodes_with_position_constraint.sort_by_key(|n| {
            get_prop(
                n,
                LayeredOptions::CROSSING_MINIMIZATION_POSITION_CHOICE_CONSTRAINT,
            )
            .unwrap_or(-1)
        });
        nodes.sort_by(|a, b| match direction {
            Direction::Undefined | Direction::Right | Direction::Left => {
                node_y(a).partial_cmp(&node_y(b)).unwrap_or(Ordering::Equal)
            }
            Direction::Down | Direction::Up => {
                node_x(a).partial_cmp(&node_x(b)).unwrap_or(Ordering::Equal)
            }
        });
    }

    fn set_interactive_strategies(&self, parent: &ElkNodeRef) {
        set_prop(
            parent,
            LayeredOptions::CROSSING_MINIMIZATION_SEMI_INTERACTIVE,
            Some(true),
        );
        set_prop(
            parent,
            LayeredOptions::LAYERING_STRATEGY,
            Some(LayeringStrategy::Interactive),
        );
        set_prop(
            parent,
            LayeredOptions::CYCLE_BREAKING_STRATEGY,
            Some(CycleBreakingStrategy::Interactive),
        );
        // Disable model order for the final run, since it destroys the ordering created by the constraints.
        set_prop(
            parent,
            LayeredOptions::CONSIDER_MODEL_ORDER_STRATEGY,
            Some(OrderingStrategy::None),
        );
        set_prop(
            parent,
            LayeredOptions::CROSSING_MINIMIZATION_FORCE_NODE_MODEL_ORDER,
            Some(false),
        );
        set_prop(
            parent,
            LayeredOptions::CROSSING_MINIMIZATION_STRATEGY,
            Some(CrossingMinimizationStrategy::LayerSweep),
        );
    }

    fn get_chain_by_layer_nodes(
        &self,
        node: &ElkNodeRef,
        layer_nodes: &[ElkNodeRef],
    ) -> Vec<ElkNodeRef> {
        let Some(pos) = index_of_node(layer_nodes, node) else {
            return vec![node.clone()];
        };
        let mut chain_nodes = vec![node.clone()];

        let mut i = pos;
        while i > 0 {
            i -= 1;
            if has_prop(
                &layer_nodes[i],
                LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF,
            ) || has_prop(
                &layer_nodes[i + 1],
                LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF,
            ) {
                chain_nodes.insert(0, layer_nodes[i].clone());
            } else {
                break;
            }
        }

        for i in (pos + 1)..layer_nodes.len() {
            if has_prop(
                &layer_nodes[i],
                LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF,
            ) || has_prop(
                &layer_nodes[i - 1],
                LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF,
            ) {
                chain_nodes.push(layer_nodes[i].clone());
            } else {
                break;
            }
        }

        chain_nodes
    }

    fn get_chain_by_all_nodes(&self, node: &ElkNodeRef, all_nodes: &[ElkNodeRef]) -> Vec<ElkNodeRef> {
        let mut chain = vec![node.clone()];
        let mut succ_name = get_prop(node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF);
        let mut pred_name = get_prop(node, LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_SUCC_OF);

        while let Some(id) = succ_name {
            let Some(succ_node) = get_elk_node(all_nodes, &id) else {
                break;
            };
            succ_name = get_prop(
                &succ_node,
                LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF,
            );
            chain.push(succ_node);
        }
        while let Some(id) = pred_name {
            let Some(pred_node) = get_elk_node(all_nodes, &id) else {
                break;
            };
            pred_name = get_prop(
                &pred_node,
                LayeredOptions::CROSSING_MINIMIZATION_IN_LAYER_PRED_OF,
            );
            chain.push(pred_node);
        }

        chain
    }
}

impl IGraphElementVisitor for InteractiveLayeredGraphVisitor {
    fn visit(&mut self, element: &ElkGraphElementRef) {
        if let ElkGraphElementRef::Node(root) = element {
            self.set_interactive_options_and_pseudo_positions(root);
        }
    }
}

fn remove_constraint_to_other_layer(
    node: &ElkNodeRef,
    property: &Property<String>,
    nodes_of_layer: &[ElkNodeRef],
) {
    if has_prop(node, property) {
        let target_in_layer = get_prop(node, property)
            .as_deref()
            .and_then(|id| get_elk_node(nodes_of_layer, id))
            .is_some();
        if !target_in_layer {
            set_prop::<String>(node, property, None);
        }
    }
}

fn get_elk_node(nodes: &[ElkNodeRef], id: &str) -> Option<ElkNodeRef> {
    nodes
        .iter()
        .find(|n| node_identifier(n).as_deref() == Some(id))
        .cloned()
}

fn node_identifier(node: &ElkNodeRef) -> Option<String> {
    let mut node_mut = node.borrow_mut();
    node_mut
        .connectable()
        .shape()
        .graph_element()
        .identifier()
        .map(|s| s.to_string())
}

fn collect_children(node: &ElkNodeRef) -> Vec<ElkNodeRef> {
    let mut node_mut = node.borrow_mut();
    node_mut.children().iter().cloned().collect()
}

fn has_prop<T: Clone + Send + Sync + 'static>(node: &ElkNodeRef, prop: &Property<T>) -> bool {
    let mut node_mut = node.borrow_mut();
    node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties()
        .has_property(prop)
}

fn get_prop<T: Clone + Send + Sync + 'static>(node: &ElkNodeRef, prop: &Property<T>) -> Option<T> {
    let mut node_mut = node.borrow_mut();
    node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties()
        .get_property(prop)
}

fn set_prop<T: Clone + Send + Sync + 'static>(
    node: &ElkNodeRef,
    prop: &Property<T>,
    value: Option<T>,
) {
    let mut node_mut = node.borrow_mut();
    node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(prop, value);
}

fn get_layer_choice_or_id(node: &ElkNodeRef) -> i32 {
    if has_prop(node, LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT) {
        get_prop(node, LayeredOptions::LAYERING_LAYER_CHOICE_CONSTRAINT).unwrap_or(-1)
    } else {
        get_prop(node, LayeredOptions::LAYERING_LAYER_ID).unwrap_or(-1)
    }
}

fn node_x(node: &ElkNodeRef) -> f64 {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().x()
}

fn node_y(node: &ElkNodeRef) -> f64 {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().y()
}

fn contains_node(list: &[ElkNodeRef], node: &ElkNodeRef) -> bool {
    list.iter().any(|n| Rc::ptr_eq(n, node))
}

fn index_of_node(list: &[ElkNodeRef], node: &ElkNodeRef) -> Option<usize> {
    list.iter().position(|n| Rc::ptr_eq(n, node))
}

fn remove_node(list: &mut Vec<ElkNodeRef>, node: &ElkNodeRef) {
    if let Some(pos) = index_of_node(list, node) {
        list.remove(pos);
    }
}
