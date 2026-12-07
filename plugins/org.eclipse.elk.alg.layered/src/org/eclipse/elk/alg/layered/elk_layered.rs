use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::alg::SharedProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::options::content_alignment::ContentAlignment;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::options::size_constraint::SizeConstraint;
use org_eclipse_elk_core::org::eclipse::elk::core::options::size_options::SizeOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::testing::TestController;
use org_eclipse_elk_core::org::eclipse::elk::core::util::{
    BasicProgressMonitor, ElkUtil, EnumSet, IElkProgressMonitor,
};
use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use crate::org::eclipse::elk::alg::layered::components::ComponentsProcessor;
use crate::org::eclipse::elk::alg::layered::compound::{
    CompoundGraphPostprocessor, CompoundGraphPreprocessor,
};
use crate::org::eclipse::elk::alg::layered::graph::{LEdgeRef, LGraph, LGraphRef, NodeType};
use crate::org::eclipse::elk::alg::layered::graph_configurator::GraphConfigurator;
use crate::org::eclipse::elk::alg::layered::options::{
    CrossingMinimizationStrategy, GraphProperties, GreedySwitchType, InternalProperties,
    LayeredOptions,
};
use crate::org::eclipse::elk::alg::layered::p5edges::splines::spline_segment::SplineSegmentRef;
use crate::org::eclipse::elk::alg::layered::trace_recorder;

/// Breaks spline-router `Arc` property cycles (`SPLINE_ROUTE_START`, `SPLINE_EDGE_CHAIN`,
/// `SPLINE_SURVIVING_EDGE`) if layout exits early due to cancellation or unwinding before
/// `FinalSplineBendpointsCalculator` finishes. Zero-cost on normal completion.
struct SplineCleanupGuard<'a> {
    graphs: &'a [LGraphRef],
    disarmed: bool,
}

impl<'a> SplineCleanupGuard<'a> {
    #[inline]
    fn new(graphs: &'a [LGraphRef]) -> Self {
        Self {
            graphs,
            disarmed: false,
        }
    }

    #[inline]
    fn disarm(&mut self) {
        self.disarmed = true;
    }
}

impl Drop for SplineCleanupGuard<'_> {
    fn drop(&mut self) {
        if self.disarmed {
            return;
        }
        for lgraph in self.graphs {
            let Some(graph_guard) = lgraph.try_lock() else {
                continue;
            };
            let layers = graph_guard.layers().clone();
            let layerless = graph_guard.layerless_nodes().clone();
            drop(graph_guard);

            let clear_node_edges = |node: &crate::org::eclipse::elk::alg::layered::graph::LNodeRef| {
                let Some(node_guard) = node.try_lock() else {
                    return;
                };
                let ports = node_guard.ports().clone();
                drop(node_guard);
                for port in ports {
                    let Some(port_guard) = port.try_lock() else {
                        continue;
                    };
                    let edges = port_guard.outgoing_edges().clone();
                    drop(port_guard);
                    for edge in edges {
                        let Some(mut edge_guard) = edge.try_lock() else {
                            continue;
                        };
                        if let Some(segments) =
                            edge_guard.get_property(InternalProperties::SPLINE_ROUTE_START)
                        {
                            edge_guard.set_property::<Vec<SplineSegmentRef>>(
                                InternalProperties::SPLINE_ROUTE_START,
                                None,
                            );
                            for seg in segments {
                                if let Some(mut sg) = seg.try_lock() {
                                    sg.source_port_owner = None;
                                    sg.target_port_owner = None;
                                    sg.source_node = None;
                                    sg.target_node = None;
                                    sg.source_port = None;
                                    sg.target_port = None;
                                    sg.left_ports.clear();
                                    sg.right_ports.clear();
                                    sg.edges.clear();
                                }
                            }
                        }
                        if edge_guard
                            .get_property(InternalProperties::SPLINE_EDGE_CHAIN)
                            .is_some()
                        {
                            edge_guard.set_property::<Vec<LEdgeRef>>(
                                InternalProperties::SPLINE_EDGE_CHAIN,
                                None,
                            );
                        }
                        if edge_guard
                            .get_property(InternalProperties::SPLINE_SURVIVING_EDGE)
                            .is_some()
                        {
                            edge_guard.set_property::<LEdgeRef>(
                                InternalProperties::SPLINE_SURVIVING_EDGE,
                                None,
                            );
                        }
                    }
                }
            };

            for layer in layers {
                let Some(layer_guard) = layer.try_lock() else {
                    continue;
                };
                let nodes = layer_guard.nodes().clone();
                drop(layer_guard);
                for node in &nodes {
                    clear_node_edges(node);
                }
            }
            for node in &layerless {
                clear_node_edges(node);
            }
        }
    }
}

thread_local! {
    static TRACE_STEP_COUNTER: Cell<usize> = const { Cell::new(0) };
    static TRACE_DIRECTORY: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static TRACE_LAYOUT_DEPTH: Cell<usize> = const { Cell::new(0) };
}

// Restore nesting on cancellation and unwinding as well as normal completion.
struct TraceLayoutScope;
impl TraceLayoutScope {
    fn enter() -> Self {
        let previous = TRACE_LAYOUT_DEPTH.get();
        TRACE_LAYOUT_DEPTH.set(previous + 1);
        if previous == 0 {
            // The parity runner selects a fresh directory per model.
            let directory = std::env::var("ELK_TRACE_DIR").ok().map(PathBuf::from);
            if TRACE_STEP_COUNTER.get() == 0 {
                if let Some(path) = directory.as_deref() {
                    ElkLayered::clear_trace_directory(path);
                }
            }
            TRACE_DIRECTORY.set(directory);
        }
        Self
    }
}
impl Drop for TraceLayoutScope {
    fn drop(&mut self) {
        let remaining = TRACE_LAYOUT_DEPTH.get() - 1;
        TRACE_LAYOUT_DEPTH.set(remaining);
        if remaining == 0 {
            TRACE_DIRECTORY.set(None);
        }
    }
}

#[cfg(debug_assertions)]
fn trace_step(message: &str) {
    if ElkTrace::global().trace {
        eprintln!("[elk-layered] {message}");
    }
}

#[cfg(not(debug_assertions))]
fn trace_step(_message: &str) {}

#[cfg(debug_assertions)]
fn trace_edge_wiring(graph: &LGraph, stage: &str) {
    if !ElkTrace::global().edge_wiring {
        return;
    }

    let layers = graph.layers().clone();
    if layers.len() < 2 {
        return;
    }

    for layer_index in 0..(layers.len() - 1) {
        let current_layer = layers[layer_index].clone();
        let next_layer = layers[layer_index + 1].clone();
        let nodes = {
            let layer_guard = current_layer.lock();
            layer_guard.nodes().clone()
        };

        for node in nodes {
            let ports = {
                let node_guard = node.lock();
                node_guard.ports().clone()
            };

            for source_port in ports {
                let outgoing = {
                    let port_guard = source_port.lock();
                    port_guard.outgoing_edges().clone()
                };

                for edge in outgoing {
                    let target_port = {
                        let edge_guard = edge.lock();
                        edge_guard.target()
                    };
                    let Some(target_port) = target_port else {
                        continue;
                    };

                    let target_layer = {
                        let port_guard = target_port.lock();
                        port_guard.node().and_then(|node| {
                            let node_guard = node.lock();
                            node_guard.layer()
                        })
                    };
                    let Some(target_layer) = target_layer else {
                        continue;
                    };

                    if !Arc::ptr_eq(&target_layer, &next_layer) {
                        continue;
                    }

                    let source_desc = {
                        let port_guard = source_port.lock();
                        port_guard.to_string()
                    };
                    let target_desc = {
                        let port_guard = target_port.lock();
                        port_guard.to_string()
                    };

                    eprintln!(
                        "rust-wiring: stage={} layer={} {} -> {}",
                        stage, layer_index, source_desc, target_desc
                    );
                }
            }
        }
    }
}

#[cfg(debug_assertions)]
fn trace_node_positions(graph: &LGraph, stage: &str) {
    if !ElkTrace::global().nodes {
        return;
    }

    let filter = ElkTrace::global().nodes_filter.clone();
    let mut nodes: Vec<(Option<usize>, usize, _)> = graph
        .layerless_nodes()
        .iter()
        .cloned()
        .map(|node| (None, 0, node))
        .collect();
    for (layer_idx, layer) in graph.layers().iter().enumerate() {
        {
            let layer_guard = layer.lock();
            nodes.extend(
                layer_guard
                    .nodes()
                    .iter()
                    .enumerate()
                    .map(|(node_idx, node)| (Some(layer_idx), node_idx, node.clone())),
            );
        }
    }

    for (layer_idx, layer_node_index, node) in nodes {
        let (
            designation,
            node_id,
            node_type,
            pos,
            size,
            margin_top,
            margin_bottom,
            label_opt,
            has_in_layer_unit,
        ) = {
            let mut node_guard = node.lock();
            let designation = node_guard.designation();
            let node_id = node_guard.shape().graph_element().id;
            let node_type = node_guard.node_type();
            let pos = *node_guard.shape().position_ref();
            let size = *node_guard.shape().size_ref();
            let margin_top = node_guard.margin().top;
            let margin_bottom = node_guard.margin().bottom;
            let has_in_layer_unit = node_guard
                .get_property(InternalProperties::IN_LAYER_LAYOUT_UNIT).and_then(|value| value.upgrade())
                .is_some();
            let label_opt = node_guard.labels().first().map(|label| {
                let label_guard = label.lock();
                label_guard.text().to_string()
            });
            (
                designation,
                node_id,
                node_type,
                pos,
                size,
                margin_top,
                margin_bottom,
                label_opt,
                has_in_layer_unit,
            )
        };

        if let Some(filter) = &filter {
            if !designation.contains(filter)
                && !label_opt
                    .as_deref()
                    .is_some_and(|label| label.contains(filter))
            {
                continue;
            }
        }

        eprintln!(
            "[elk-layered][nodes] stage={} layer={} layer_idx={} node={} id={} type={:?} label={:?} has_unit={} pos=({:.3},{:.3}) size=({:.3},{:.3}) margin=({:.3},{:.3})",
            stage,
            if layer_idx.is_some() {
                layer_idx
                    .map(|index| index.to_string())
                    .unwrap_or_else(|| "?".to_owned())
            } else {
                "layerless".to_owned()
            },
            layer_node_index,
            designation,
            node_id,
            node_type,
            label_opt,
            has_in_layer_unit,
            pos.x,
            pos.y,
            size.x,
            size.y,
            margin_top,
            margin_bottom
        );
    }
}

pub struct ElkLayered {
    graph_configurator: GraphConfigurator,
    components_processor: ComponentsProcessor,
    compound_graph_preprocessor: CompoundGraphPreprocessor,
    compound_graph_postprocessor: CompoundGraphPostprocessor,
    test_controller: Option<usize>,
}

pub struct TestExecutionState {
    graphs: Vec<LGraphRef>,
    step: usize,
}

impl TestExecutionState {
    pub fn graphs(&self) -> &[LGraphRef] {
        &self.graphs
    }
}

impl ElkLayered {
    pub fn new() -> Self {
        ElkLayered {
            graph_configurator: GraphConfigurator::new(),
            components_processor: ComponentsProcessor::new(),
            compound_graph_preprocessor: CompoundGraphPreprocessor::new(),
            compound_graph_postprocessor: CompoundGraphPostprocessor::new(),
            test_controller: None,
        }
    }

    pub fn do_layout(&mut self, lgraph: &LGraphRef, monitor: Option<&mut dyn IElkProgressMonitor>) {
        match monitor {
            Some(monitor) => self.do_layout_with_monitor(lgraph, monitor),
            None => {
                let mut default_monitor = BasicProgressMonitor::new();
                default_monitor.with_max_hierarchy_levels(0);
                self.do_layout_with_monitor(lgraph, &mut default_monitor);
            }
        }
    }

    pub fn do_compound_layout(
        &mut self,
        lgraph: &LGraphRef,
        monitor: Option<&mut dyn IElkProgressMonitor>,
    ) {
        match monitor {
            Some(monitor) => self.do_compound_layout_with_monitor(lgraph, monitor),
            None => {
                let mut default_monitor = BasicProgressMonitor::new();
                default_monitor.with_max_hierarchy_levels(0);
                self.do_compound_layout_with_monitor(lgraph, &mut default_monitor);
            }
        }
    }

    /// Reset the trace step counter. Call this at the start of each layout run.
    pub fn reset_trace_step_counter() {
        TRACE_STEP_COUNTER.set(0);
    }

    /// Remove all `step_*.json` files from the ELK_TRACE_DIR directory.
    fn clear_trace_directory(trace_dir: &Path) {
        if let Ok(entries) = std::fs::read_dir(trace_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "json") {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if name.starts_with("step_") {
                            let _ = std::fs::remove_file(&path);
                        }
                    }
                }
            }
        }
    }

    /// Record a trace snapshot when tracing is enabled for the outermost root graph.
    fn record_trace_snapshot_for_root(graph: &LGraph, processor_name: &str) {
        if TRACE_LAYOUT_DEPTH.get() != 1 || graph.parent_node().is_some() {
            return;
        }
        TRACE_DIRECTORY.with_borrow(|directory| {
            if let Some(path) = directory {
                let step = TRACE_STEP_COUNTER.get();
                TRACE_STEP_COUNTER.set(step + 1);
                if let Err(e) = trace_recorder::serialize_lgraph_snapshot(graph, step, processor_name, path) {
                    panic!("failed to write trace snapshot step={step} proc={processor_name}: {e}");
                }
            }
        });
    }

    fn do_layout_with_monitor(
        &mut self,
        lgraph: &LGraphRef,
        monitor: &mut dyn IElkProgressMonitor,
    ) {
        monitor.begin("Layered layout", 1.0);
        let _trace_scope = TraceLayoutScope::enter();

        self.graph_configurator.prepare_graph_for_layout(lgraph);

        let components = self.components_processor.split(lgraph);
        if components.len() == 1 {
            self.layout_component(&components[0], monitor);
        } else {
            let comp_work = 1.0 / components.len().max(1) as f32;
            for component in &components {
                if monitor.is_canceled() {
                    return;
                }
                let mut sub_monitor = monitor.sub_task(comp_work);
                self.layout_component(component, sub_monitor.as_mut());
            }
        }

        self.components_processor.combine(&components, lgraph);
        self.resize_graph(lgraph);

        monitor.done();
    }

    fn do_compound_layout_with_monitor(
        &mut self,
        lgraph: &LGraphRef,
        monitor: &mut dyn IElkProgressMonitor,
    ) {
        let _trace_scope = TraceLayoutScope::enter();

        trace_step("compound layout: begin");
        monitor.begin("Layered layout", 2.0);

        let mut pre_monitor = monitor.sub_task(1.0);
        trace_step("compound layout: preprocessor start");
        {
            let graph_guard = lgraph.lock();
            self.notify_processor_ready_with_graph(&graph_guard, &self.compound_graph_preprocessor);
        }
        self.compound_graph_preprocessor
            .process_with_ref(lgraph, pre_monitor.as_mut());
        {
            let graph_guard = lgraph.lock();
            self.notify_processor_finished_with_graph(
                &graph_guard,
                &self.compound_graph_preprocessor,
            );
            Self::record_trace_snapshot_for_root(&graph_guard, "CompoundGraphPreprocessor");
        }
        trace_step("compound layout: preprocessor done");

        let mut layout_monitor = monitor.sub_task(1.0);
        trace_step("compound layout: hierarchical layout start");
        self.hierarchical_layout(lgraph, layout_monitor.as_mut());
        trace_step("compound layout: hierarchical layout done");

        let mut post_monitor = monitor.sub_task(1.0);
        trace_step("compound layout: postprocessor start");
        {
            let graph_guard = lgraph.lock();
            self.notify_processor_ready_with_graph(
                &graph_guard,
                &self.compound_graph_postprocessor,
            );
        }
        self.compound_graph_postprocessor
            .process_with_ref(lgraph, post_monitor.as_mut());
        {
            let graph_guard = lgraph.lock();
            self.notify_processor_finished_with_graph(
                &graph_guard,
                &self.compound_graph_postprocessor,
            );
            Self::record_trace_snapshot_for_root(&graph_guard, "CompoundGraphPostprocessor");
        }
        trace_step("compound layout: postprocessor done");

        monitor.done();
        trace_step("compound layout: done");
    }

    pub fn prepare_layout_test(&mut self, lgraph: &LGraphRef) -> TestExecutionState {
        self.graph_configurator.prepare_graph_for_layout(lgraph);
        let graphs = self.components_processor.split(lgraph);
        TestExecutionState { graphs, step: 0 }
    }

    pub fn is_layout_test_finished(&self, state: &TestExecutionState) -> bool {
        let processors = match self.processors_for_state(state) {
            Some(processors) => processors,
            None => return true,
        };
        state.step >= processors.len()
    }

    pub fn run_layout_test_until<T: 'static>(
        &mut self,
        inclusive: bool,
        state: &mut TestExecutionState,
    ) {
        let processors = match self.processors_for_state(state) {
            Some(processors) => processors,
            None => return,
        };

        let target_id = TypeId::of::<T>();
        let target_name = std::any::type_name::<T>();
        let mut phase_index = state.step;
        while phase_index < processors.len() {
            let matches = {
                let proc_guard = processors[phase_index].lock();
                proc_guard.as_ref().type_id() == target_id
                    || proc_guard.as_ref().type_name() == target_name
            };
            if matches {
                if inclusive {
                    phase_index += 1;
                }
                break;
            }
            phase_index += 1;
        }

        while state.step < phase_index {
            if let Some(processor) = processors.get(state.step) {
                self.layout_test(&state.graphs, processor);
            }
            state.step += 1;
        }
    }

    pub fn run_layout_test_step(&mut self, state: &mut TestExecutionState) {
        if self.is_layout_test_finished(state) {
            panic!("Current layout test run has finished.");
        }
        let processors = match self.processors_for_state(state) {
            Some(processors) => processors,
            None => return,
        };
        if let Some(processor) = processors.get(state.step) {
            self.layout_test(&state.graphs, processor);
        }
        state.step += 1;
    }

    pub fn get_layout_test_configuration(
        &self,
        state: &TestExecutionState,
    ) -> Vec<SharedProcessor<LGraph>> {
        self.processors_for_state(state).unwrap_or_default()
    }

    pub fn set_test_controller(&mut self, controller: Option<*mut TestController>) {
        self.test_controller = controller.map(|ptr| ptr as usize);
    }

    fn hierarchical_layout(&mut self, lgraph: &LGraphRef, monitor: &mut dyn IElkProgressMonitor) {
        let graphs = self.collect_all_graphs_bottom_up(lgraph);
        self.review_and_correct_hierarchical_processors(lgraph, &graphs);

        struct GraphAndAlgorithm {
            graph: LGraphRef,
            processors: Vec<SharedProcessor<LGraph>>,
            index: usize,
        }

        let mut total_work = 0.0;
        let mut graphs_and_algorithms: Vec<GraphAndAlgorithm> = Vec::with_capacity(graphs.len());
        for graph in &graphs {
            self.graph_configurator.prepare_graph_for_layout(graph);
            let processors = {
                let guard = graph.lock();
                guard.get_property(InternalProperties::PROCESSORS).unwrap_or_default()
            };
            total_work += processors.len() as f32;
            graphs_and_algorithms.push(GraphAndAlgorithm {
                graph: graph.clone(),
                processors,
                index: 0,
            });
        }

        monitor.begin("Recursive hierarchical layout", total_work);
        if graphs_and_algorithms.is_empty() {
            monitor.done();
            return;
        }

        let root_index = graphs_and_algorithms
            .iter()
            .position(|entry| {
                let graph_guard = entry.graph.lock();
                graph_guard.parent_node().is_none()
            })
            .unwrap_or_else(|| graphs_and_algorithms.len().saturating_sub(1));

        let mut spline_cleanup = SplineCleanupGuard::new(&graphs);
        while graphs_and_algorithms[root_index].index
            < graphs_and_algorithms[root_index].processors.len()
        {
            for entry in &mut graphs_and_algorithms {
                while !monitor.is_canceled() {
                    let (graph, processor, is_root, hierarchy_aware) = {
                        if entry.index >= entry.processors.len() {
                            break;
                        }

                        let graph = entry.graph.clone();
                        let is_root = {
                            let graph_guard = graph.lock();
                            graph_guard.parent_node().is_none()
                        };
                        let processor = entry.processors[entry.index].clone();
                        entry.index += 1;
                        let hierarchy_aware = {
                            let processor_guard = processor.lock();
                            processor_guard.is_hierarchy_aware()
                        };
                        (graph, processor, is_root, hierarchy_aware)
                    };

                    if !hierarchy_aware {
                        let mut sub_monitor = monitor.sub_task(1.0);
                        self.run_processor_for_graph(&graph, &processor, sub_monitor.as_mut());
                        continue;
                    }

                    if is_root {
                        let mut sub_monitor = monitor.sub_task(1.0);
                        self.run_processor_for_graph(&graph, &processor, sub_monitor.as_mut());
                    }
                    break;
                }

                if monitor.is_canceled() {
                    return;
                }
            }
        }

        spline_cleanup.disarm();
        monitor.done();
    }

    fn collect_all_graphs_bottom_up(&self, root: &LGraphRef) -> Vec<LGraphRef> {
        // Mirror Java's stack-based push/pop order to keep hierarchy traversal stable.
        let mut collected: VecDeque<LGraphRef> = VecDeque::new();
        let mut continue_searching: VecDeque<LGraphRef> = VecDeque::new();
        collected.push_front(root.clone());
        continue_searching.push_front(root.clone());

        while let Some(graph) = continue_searching.pop_front() {
            let nodes = {
                let guard = graph.lock();
                guard.layerless_nodes().clone()
            };
            for node in nodes {
                let nested = {
                    let node_guard = node.lock();
                    node_guard.nested_graph()
                };
                if let Some(nested) = nested {
                    collected.push_front(nested.clone());
                    continue_searching.push_front(nested);
                }
            }
        }

        collected.into_iter().collect()
    }

    fn layout_component(&mut self, lgraph: &LGraphRef, monitor: &mut dyn IElkProgressMonitor) {
        let processors = {
            let graph_guard = lgraph.lock();
            graph_guard
                .get_property(InternalProperties::PROCESSORS)
                .unwrap_or_default()
        };

        if processors.is_empty() {
            return;
        }

        let monitor_progress = 1.0 / processors.len() as f32;
        let mut spline_cleanup = SplineCleanupGuard::new(std::slice::from_ref(lgraph));

        for processor in processors.iter() {
            if monitor.is_canceled() {
                return;
            }

            let mut sub_monitor = monitor.sub_task(monitor_progress);
            self.run_processor_for_graph(lgraph, processor, sub_monitor.as_mut());
        }
        spline_cleanup.disarm();
    }

    fn run_processor_for_graph(
        &mut self,
        lgraph: &LGraphRef,
        processor: &SharedProcessor<LGraph>,
        monitor: &mut dyn IElkProgressMonitor,
    ) {
        {
            let mut graph_guard = lgraph.lock();
            let mut proc_guard = processor.lock();
            let proc_name = proc_guard.type_name();
            let is_root = graph_guard.parent_node().is_none();
            if ElkTrace::global().crossmin {
                eprintln!(
                    "crossmin: processor start graph_ptr={:p} is_root={} proc={}",
                    Arc::as_ptr(lgraph),
                    is_root,
                    proc_name
                );
            }
            #[cfg(debug_assertions)]
            if ElkTrace::global().trace {
                trace_step(&format!("processor start: {proc_name}"));
            }
            self.notify_processor_ready_with_graph(&graph_guard, proc_guard.as_ref());
            proc_guard.process(&mut *graph_guard, monitor);
            self.notify_processor_finished_with_graph(&graph_guard, proc_guard.as_ref());
            #[cfg(debug_assertions)]
            {
                let flags = ElkTrace::global();
                if flags.edge_wiring || flags.nodes {
                    let stage = format!("after {proc_name}");
                    trace_edge_wiring(&graph_guard, &stage);
                    trace_node_positions(&graph_guard, &stage);
                }
                if flags.trace {
                    trace_step(&format!("processor done: {proc_name}"));
                }
            }
            // Trace recording: serialize LGraph snapshot to JSON after each step.
            // Only trace the outermost layout (depth==1) to match Java behavior.
            if is_root {
                Self::record_trace_snapshot_for_root(&graph_guard, proc_name);
            }
            if ElkTrace::global().crossmin {
                eprintln!(
                    "crossmin: processor done graph_ptr={:p} is_root={} proc={}",
                    Arc::as_ptr(lgraph),
                    is_root,
                    proc_name
                );
            }
        }
    }

    fn layout_test(&mut self, graphs: &[LGraphRef], processor: &SharedProcessor<LGraph>) {
        for graph in graphs {
            let mut graph_guard = graph.lock();
            let mut proc_guard = processor.lock();
            let mut monitor = BasicProgressMonitor::new();
            proc_guard.process(&mut *graph_guard, &mut monitor);
        }
    }

    fn processors_for_state(
        &self,
        state: &TestExecutionState,
    ) -> Option<Vec<SharedProcessor<LGraph>>> {
        let graph = state.graphs.first()?.clone();
        let graph_guard = graph.lock();
        Some(
            graph_guard
                .get_property(InternalProperties::PROCESSORS)
                .unwrap_or_default(),
        )
    }

    fn review_and_correct_hierarchical_processors(&self, root: &LGraphRef, graphs: &[LGraphRef]) {
        let (root_crossing_minimization, root_greedy_switch_type) = {
            let root_guard = root.lock();
            (
                root_guard
                    .get_property(LayeredOptions::CROSSING_MINIMIZATION_STRATEGY)
                    .unwrap_or(CrossingMinimizationStrategy::LayerSweep),
                root_guard
                    .get_property(
                        LayeredOptions::CROSSING_MINIMIZATION_GREEDY_SWITCH_HIERARCHICAL_TYPE,
                    )
                    .unwrap_or(GreedySwitchType::Off),
            )
        };

        for graph in graphs {
            let mut graph_guard = graph.lock();
            let child_crossing_minimization = graph_guard
                .get_property(LayeredOptions::CROSSING_MINIMIZATION_STRATEGY)
                .unwrap_or(CrossingMinimizationStrategy::LayerSweep);
            if child_crossing_minimization != root_crossing_minimization {
                // Java names the strategy and prints the child graph.
                let strategy = match child_crossing_minimization {
                    CrossingMinimizationStrategy::LayerSweep => "LAYER_SWEEP",
                    CrossingMinimizationStrategy::MedianLayerSweep => "MEDIAN_LAYER_SWEEP",
                    CrossingMinimizationStrategy::Interactive => "INTERACTIVE",
                    CrossingMinimizationStrategy::None => "NONE",
                };
                panic!(
                    "org.eclipse.elk.core.UnsupportedGraphException: The hierarchy aware processor {} in child node {} is only allowed if the root node specifies the same hierarchical processor.",
                    strategy, *graph_guard
                );
            }
            graph_guard.set_property(
                LayeredOptions::CROSSING_MINIMIZATION_GREEDY_SWITCH_HIERARCHICAL_TYPE,
                Some(root_greedy_switch_type),
            );
        }
    }

    fn notify_processor_ready_with_graph(
        &self,
        graph: &LGraph,
        processor: &dyn ILayoutProcessor<LGraph>,
    ) {
        let Some(controller) = self.test_controller else {
            return;
        };
        let is_root = graph.parent_node().is_none();
        let graph_any: &dyn std::any::Any = graph;
        let processor_any: &dyn std::any::Any = processor;
        // SAFETY: `test_controller` raw pointer is set from a mutable reference at the start
        // of the layout pass. Layout is single-threaded and the controller outlives the pass.
        unsafe {
            (*(controller as *mut TestController)).notify_processor_ready(
                graph_any,
                processor_any,
                is_root,
            );
        }
    }

    fn notify_processor_finished_with_graph(
        &self,
        graph: &LGraph,
        processor: &dyn ILayoutProcessor<LGraph>,
    ) {
        let Some(controller) = self.test_controller else {
            return;
        };
        let is_root = graph.parent_node().is_none();
        let graph_any: &dyn std::any::Any = graph;
        let processor_any: &dyn std::any::Any = processor;
        // SAFETY: Same invariant as `notify_processor_ready` above.
        unsafe {
            (*(controller as *mut TestController)).notify_processor_finished(
                graph_any,
                processor_any,
                is_root,
            );
        }
    }

    fn resize_graph(&self, lgraph: &LGraphRef) {
        let (size_constraints, size_options, min_size, fixed_graph_size, calculated_size) = {
            let graph_guard = lgraph.lock();
            let size_constraints = graph_guard
                .get_property(LayeredOptions::NODE_SIZE_CONSTRAINTS)
                .unwrap_or_else(EnumSet::none_of);
            let size_options = graph_guard
                .get_property(CoreOptions::NODE_SIZE_OPTIONS)
                .unwrap_or_else(EnumSet::none_of);
            let min_size = graph_guard
                .get_property(CoreOptions::NODE_SIZE_MINIMUM)
                .unwrap_or_default();
            let fixed_graph_size = graph_guard
                .get_property(CoreOptions::NODE_SIZE_FIXED_GRAPH_SIZE)
                .unwrap_or(false);
            let calculated_size = graph_guard.actual_size();
            (
                size_constraints,
                size_options,
                min_size,
                fixed_graph_size,
                calculated_size,
            )
        };

        let mut adjusted_size = calculated_size;
        if size_constraints.contains(&SizeConstraint::MinimumSize) {
            let mut min_size = min_size;
            if size_options.contains(&SizeOptions::DefaultMinimumSize) {
                if min_size.x <= 0.0 {
                    min_size.x = ElkUtil::DEFAULT_MIN_WIDTH;
                }
                if min_size.y <= 0.0 {
                    min_size.y = ElkUtil::DEFAULT_MIN_HEIGHT;
                }
            }
            adjusted_size.x = adjusted_size.x.max(min_size.x);
            adjusted_size.y = adjusted_size.y.max(min_size.y);
        }

        if ElkTrace::global().resize {
            let graph_guard = lgraph.lock();
            let parent_id = graph_guard
                .parent_node()
                .map(|node| {
                    let mut n = node.lock();
                    n.shape().graph_element().id
                })
                .unwrap_or(-1);
            let size = *graph_guard.size_ref();
            let padding = graph_guard.padding_ref().clone();
            let offset = *graph_guard.offset_ref();
            eprintln!(
                "[elk-layered][resize] parent={} size=({:.1},{:.1}) pad=({:.1},{:.1},{:.1},{:.1}) off=({:.1},{:.1}) constraints={:?} size_options={:?} min=({:.1},{:.1}) fixed={} calc=({:.1},{:.1}) adj=({:.1},{:.1})",
                parent_id,
                size.x,
                size.y,
                padding.left,
                padding.top,
                padding.right,
                padding.bottom,
                offset.x,
                offset.y,
                size_constraints,
                size_options,
                min_size.x,
                min_size.y,
                fixed_graph_size,
                calculated_size.x,
                calculated_size.y,
                adjusted_size.x,
                adjusted_size.y
            );
        }

        if !fixed_graph_size {
            self.resize_graph_no_really(lgraph, calculated_size, adjusted_size);
        }
    }

    fn resize_graph_no_really(&self, lgraph: &LGraphRef, old_size: KVector, new_size: KVector) {
        let (content_alignment, graph_properties) = {
            let graph_guard = lgraph.lock();
            let content_alignment = graph_guard
                .get_property(CoreOptions::CONTENT_ALIGNMENT)
                .unwrap_or_else(EnumSet::none_of);
            let graph_properties = graph_guard
                .get_property(InternalProperties::GRAPH_PROPERTIES)
                .unwrap_or_else(EnumSet::none_of);
            (content_alignment, graph_properties)
        };

        if new_size.x > old_size.x {
            if content_alignment.contains(&ContentAlignment::HCenter) {
                let mut graph_guard = lgraph.lock();
                graph_guard.offset().x += (new_size.x - old_size.x) / 2.0;
            } else if content_alignment.contains(&ContentAlignment::HRight) {
                let mut graph_guard = lgraph.lock();
                graph_guard.offset().x += new_size.x - old_size.x;
            }
        }

        if new_size.y > old_size.y {
            if content_alignment.contains(&ContentAlignment::VCenter) {
                let mut graph_guard = lgraph.lock();
                graph_guard.offset().y += (new_size.y - old_size.y) / 2.0;
            } else if content_alignment.contains(&ContentAlignment::VBottom) {
                let mut graph_guard = lgraph.lock();
                graph_guard.offset().y += new_size.y - old_size.y;
            }
        }

        if graph_properties.contains(&GraphProperties::ExternalPorts)
            && (new_size.x > old_size.x || new_size.y > old_size.y)
        {
            let nodes = {
                let guard = lgraph.lock();
                guard.layerless_nodes().clone()
            };
            for node in nodes {
                let mut node_guard = node.lock();
                if node_guard.node_type() != NodeType::ExternalPort {
                    continue;
                }
                let ext_side = node_guard
                    .get_property(InternalProperties::EXT_PORT_SIDE)
                    .unwrap_or(PortSide::Undefined);
                if ext_side == PortSide::East {
                    node_guard.shape().position().x += new_size.x - old_size.x;
                } else if ext_side == PortSide::South {
                    node_guard.shape().position().y += new_size.y - old_size.y;
                }
            }
        }

        {
            let mut graph_guard = lgraph.lock();
            let padding = graph_guard.padding_ref().clone();
            graph_guard.size().x = new_size.x - padding.left - padding.right;
            graph_guard.size().y = new_size.y - padding.top - padding.bottom;
        }
    }
}

impl Default for ElkLayered {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod trace_scope_tests {
    use super::*;

    #[test]
    fn trace_scope_restores_thread_state_after_unwinding() {
        assert_eq!(TRACE_LAYOUT_DEPTH.get(), 0);
        let result = std::panic::catch_unwind(|| {
            let _outer = TraceLayoutScope::enter();
            TRACE_DIRECTORY.set(Some(PathBuf::from("outer-trace")));
            let _inner = TraceLayoutScope::enter();
            TRACE_DIRECTORY.with_borrow(|path| {
                assert_eq!(path.as_deref(), Some(Path::new("outer-trace")));
            });
            assert_eq!(TRACE_LAYOUT_DEPTH.get(), 2);
            panic!("simulated layout failure");
        });
        assert!(result.is_err());
        assert_eq!(TRACE_LAYOUT_DEPTH.get(), 0);
        TRACE_DIRECTORY.with_borrow(|path| assert!(path.is_none()));
        let _next = TraceLayoutScope::enter();
        assert_eq!(TRACE_LAYOUT_DEPTH.get(), 1);
    }

    #[test]
    fn trace_depth_is_local_to_the_layout_thread() {
        let _scope = TraceLayoutScope::enter();
        std::thread::spawn(|| assert_eq!(TRACE_LAYOUT_DEPTH.get(), 0))
            .join()
            .unwrap();
        assert_eq!(TRACE_LAYOUT_DEPTH.get(), 1);
    }
}
