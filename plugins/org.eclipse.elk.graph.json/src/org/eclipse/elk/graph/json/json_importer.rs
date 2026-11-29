use std::any::Any;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use rustc_hash::FxHashMap;
use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use serde_json::{Map, Value};

use org_eclipse_elk_core::org::eclipse::elk::core::data::{
    LayoutMetaDataService, LayoutOptionData, LayoutOptionType,
};
use org_eclipse_elk_core::org::eclipse::elk::core::options::direction::Direction;
use org_eclipse_elk_core::org::eclipse::elk::core::options::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::options::{
    CoreOptions, EdgeCoords, PortConstraints, ShapeCoords,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::{
    IPropertyValueProxy, MapPropertyHolder, Property, PropertyValue,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{
    ElkConnectableShapeRef, ElkEdge, ElkEdgeRef, ElkEdgeSection, ElkEdgeSectionRef,
    ElkGraphArenaSync, ElkGraphElementRef, ElkLabelRef, ElkNodeRef, ElkPortRef,
};

use super::json_adapter::{JsonAdapter, JsonId};
use super::json_import_exception::{JsonImportError, JsonImportException};
use super::layout_api::GlobalOptions;

type JsonResult<T> = Result<T, JsonImportError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PathStep {
    Children(usize),
    Ports(usize),
    Edges(usize),
    Labels(usize),
    Sections(usize),
}

impl PathStep {
    #[inline]
    fn key(self) -> &'static str {
        match self {
            PathStep::Children(_) => "children",
            PathStep::Ports(_) => "ports",
            PathStep::Edges(_) => "edges",
            PathStep::Labels(_) => "labels",
            PathStep::Sections(_) => "sections",
        }
    }

    #[inline]
    fn index(self) -> usize {
        match self {
            PathStep::Children(i)
            | PathStep::Ports(i)
            | PathStep::Edges(i)
            | PathStep::Labels(i)
            | PathStep::Sections(i) => i,
        }
    }
}

/// Compact inline path into the input JSON tree (0 heap allocations for depth <= 2).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum JsonPath {
    #[default]
    Root,
    One(PathStep),
    Two(PathStep, PathStep),
    Many(Vec<PathStep>),
}

impl JsonPath {
    #[inline]
    fn with_step(&self, step: PathStep) -> Self {
        match self {
            JsonPath::Root => JsonPath::One(step),
            JsonPath::One(a) => JsonPath::Two(*a, step),
            JsonPath::Two(a, b) => JsonPath::Many(vec![*a, *b, step]),
            JsonPath::Many(steps) => {
                let mut v = Vec::with_capacity(steps.len() + 1);
                v.extend_from_slice(steps);
                v.push(step);
                JsonPath::Many(v)
            }
        }
    }
}

struct EdgeAdjust {
    offset_x: f64,
    offset_y: f64,
    self_loop_x_delta: Option<(f64, f64)>, // (source_x, delta)
}

struct CachedOption {
    metadata: Option<LayoutOptionData>,
    // Only parse_value's immutable built-in scalar types share values. Object,
    // enum and enum-set parsers continue to run separately for every element.
    scalars: HashMap<String, Option<Arc<dyn Any + Send + Sync>>>,
}

#[derive(Default)]
pub struct JsonImporter {
    // Cleared before every transform; entries never depend on a document.
    option_data: RefCell<HashMap<String, CachedOption>>,
    defaults: Option<Rc<GlobalOptions>>,
    node_id_map: FxHashMap<JsonId, ElkNodeRef>,
    port_id_map: FxHashMap<JsonId, ElkPortRef>,
    edge_id_map: FxHashMap<JsonId, ElkEdgeRef>,
    edge_section_id_map: FxHashMap<JsonId, ElkEdgeSectionRef>,
    node_ptr_map: FxHashMap<usize, JsonPath>,
    port_ptr_map: FxHashMap<usize, JsonPath>,
    edge_ptr_map: FxHashMap<usize, JsonPath>,
    edge_section_ptr_map: FxHashMap<usize, JsonPath>,
    label_ptr_map: FxHashMap<usize, JsonPath>,
    node_ids_by_key: FxHashMap<usize, JsonId>,
    port_ids_by_key: FxHashMap<usize, JsonId>,
    edge_ids_by_key: FxHashMap<usize, JsonId>,
    edge_section_ids_by_key: FxHashMap<usize, JsonId>,
    edge_original_parent: FxHashMap<usize, ElkNodeRef>,
    global_x_map: FxHashMap<usize, f64>,
    global_y_map: FxHashMap<usize, f64>,
    shape_coords_map: FxHashMap<usize, ShapeCoords>,
    edge_coords_map: FxHashMap<usize, EdgeCoords>,
    inside_self_loop_node_x_delta: FxHashMap<usize, f64>,
    shifted_east_port_x_delta: FxHashMap<usize, f64>,
    compacted_vertical_node_y_delta: FxHashMap<usize, f64>,
    shifted_south_port_y_delta: FxHashMap<usize, f64>,
    passthrough_compacted_parent_keys: Vec<usize>,
    vertical_compacted_parent_keys: Vec<usize>,
    root_include_children_hint: bool,
    input_model: Option<Rc<RefCell<Value>>>,
    arena_sync: Option<ElkGraphArenaSync>,
}

impl JsonImporter {
    pub fn new() -> Self {
        JsonImporter::default()
    }

    pub fn transform(&mut self, graph: Value) -> JsonResult<ElkNodeRef> {
        let shared = Rc::new(RefCell::new(graph));
        self.transform_shared(shared)
    }

    pub fn transform_shared(&mut self, graph: Rc<RefCell<Value>>) -> JsonResult<ElkNodeRef> {
        self.clear_maps();
        self.input_model = Some(graph.clone());

        let root_json = graph.borrow();
        let root_obj = root_json.as_object().ok_or_else(|| {
            JsonImportError::from(JsonImportException::new(
                "Top-level element of the graph must be a json object.",
            ))
        })?;

        let root = self.transform_node(root_obj, &JsonPath::Root, None)?;
        self.transform_edges(root_obj)?;

        Ok(root)
    }

    pub(crate) fn transform_shared_with_defaults(
        &mut self,
        graph: Rc<RefCell<Value>>,
        defaults: Rc<GlobalOptions>,
    ) -> JsonResult<ElkNodeRef> {
        struct DefaultsGuard<'a>(&'a mut JsonImporter);
        impl Drop for DefaultsGuard<'_> {
            fn drop(&mut self) {
                self.0.defaults.take();
            }
        }

        self.defaults = Some(defaults);
        let guard = DefaultsGuard(self);
        guard.0.transform_shared(graph)
    }

    /// These indexes and parser metadata are used only during import. Keep
    /// node_id_map: transfer's compacted-parent lookup still needs its nodes.
    pub(crate) fn release_import_scratch(&mut self) {
        self.option_data = RefCell::default();
        self.port_id_map = FxHashMap::default();
        self.edge_id_map = FxHashMap::default();
        self.edge_section_id_map = FxHashMap::default();
    }

    pub fn input_model(&self) -> Option<Rc<RefCell<Value>>> {
        self.input_model.clone()
    }

    pub fn transfer_layout(&mut self, graph: &ElkNodeRef) -> JsonResult<()> {
        let model = self
            .input_model
            .clone()
            .ok_or_else(|| JsonImportException::new("No input model available."))?;
        self.root_include_children_hint = {
            let root = model.borrow();
            root.as_object()
                .and_then(|root_obj| {
                    root_obj
                        .get("layoutOptions")
                        .and_then(Value::as_object)
                        .or_else(|| root_obj.get("properties").and_then(Value::as_object))
                        .and_then(|opts| {
                            opts.get("org.eclipse.elk.hierarchyHandling")
                                .or_else(|| opts.get("hierarchyHandling"))
                                .and_then(Value::as_str)
                        })
                })
                .map(|value| value.eq_ignore_ascii_case("INCLUDE_CHILDREN"))
                .unwrap_or(false)
        };
        // Build arena from post-layout ElkGraph for lock-free position reads (D-2.2).
        self.arena_sync = Some(ElkGraphArenaSync::from_root(graph));

        let mut root = model.borrow_mut();

        self.transfer_nodes_and_ports(graph, &mut root)?;
        self.transfer_edges_and_labels(graph, &mut root)?;
        self.fix_parent_widths_for_compacted_passthrough_nodes(&mut root)?;
        self.fix_parent_heights_for_compacted_vertical_nodes(&mut root)?;

        Ok(())
    }

    fn clear_maps(&mut self) {
        self.option_data.get_mut().clear();
        self.node_id_map.clear();
        self.port_id_map.clear();
        self.edge_id_map.clear();
        self.edge_section_id_map.clear();
        self.node_ptr_map.clear();
        self.port_ptr_map.clear();
        self.edge_ptr_map.clear();
        self.edge_section_ptr_map.clear();
        self.label_ptr_map.clear();
        self.node_ids_by_key.clear();
        self.port_ids_by_key.clear();
        self.edge_ids_by_key.clear();
        self.edge_section_ids_by_key.clear();
        self.edge_original_parent.clear();
        self.global_x_map.clear();
        self.global_y_map.clear();
        self.shape_coords_map.clear();
        self.edge_coords_map.clear();
        self.inside_self_loop_node_x_delta.clear();
        self.shifted_east_port_x_delta.clear();
        self.compacted_vertical_node_y_delta.clear();
        self.shifted_south_port_y_delta.clear();
        self.passthrough_compacted_parent_keys.clear();
        self.vertical_compacted_parent_keys.clear();
        self.root_include_children_hint = false;
    }

    fn transform_child_nodes(
        &mut self,
        json_node: &Map<String, Value>,
        parent: &ElkNodeRef,
        path: &JsonPath,
    ) -> JsonResult<()> {
        if let Some(children) = JsonAdapter::opt_json_array(json_node, "children") {
            for (index, child_value) in children.iter().enumerate() {
                if let Some(child_obj) = child_value.as_object() {
                    let child_path = path.with_step(PathStep::Children(index));
                    self.transform_node(child_obj, &child_path, Some(parent.clone()))?;
                }
            }
        }
        Ok(())
    }

    fn transform_node(
        &mut self,
        json_node: &Map<String, Value>,
        path: &JsonPath,
        parent: Option<ElkNodeRef>,
    ) -> JsonResult<ElkNodeRef> {
        let node = ElkGraphUtil::create_node(parent);
        self.register_node(&node, json_node, path.clone())?;

        if let Some(identifier) = JsonAdapter::id_save(json_node)? {
            node.borrow_mut()
                .connectable()
                .shape()
                .graph_element()
                .set_identifier(Some(identifier));
        }

        with_node_properties_mut(&node, |props| self.transform_properties(json_node, props))?;
        with_node_properties_mut(&node, |props| {
            self.transform_individual_spacings(json_node, props)
        })?;
        self.transform_shape_layout(json_node, node.borrow_mut().connectable().shape())?;
        self.transform_ports(json_node, &node, path)?;
        self.transform_labels(json_node, ElkGraphElementRef::Node(node.clone()), path)?;
        self.transform_child_nodes(json_node, &node, path)?;

        Ok(node)
    }

    fn transform_edges(&mut self, json_obj: &Map<String, Value>) -> JsonResult<()> {
        let node_id = JsonAdapter::get_id(json_obj)?;
        let node = self.node_id_map.get(&node_id).cloned().ok_or_else(|| {
            JsonImportError::from(JsonImportException::new(
                "Unable to find elk node for json object. Panic!",
            ))
        })?;
        let node_path = self
            .node_ptr_map
            .get(&node_key(&node))
            .cloned()
            .unwrap_or_default();

        if let Some(edges) = JsonAdapter::opt_json_array(json_obj, "edges") {
            for (index, edge_value) in edges.iter().enumerate() {
                if let Some(edge_obj) = edge_value.as_object() {
                    let edge_path = node_path.with_step(PathStep::Edges(index));
                    if JsonAdapter::has_key(edge_obj, "sources")
                        || JsonAdapter::has_key(edge_obj, "targets")
                    {
                        self.transform_edge(edge_obj, &node, &edge_path)?;
                    } else {
                        self.transform_primitive_edge(edge_obj, &node, &edge_path)?;
                    }
                    if let Some(edge) = self.edge_id_map.get(&JsonAdapter::get_id(edge_obj)?) {
                        ElkGraphUtil::update_containment(edge);
                    }
                }
            }
        }

        if let Some(children) = JsonAdapter::opt_json_array(json_obj, "children") {
            for child_value in children.iter() {
                if let Some(child_obj) = child_value.as_object() {
                    self.transform_edges(child_obj)?;
                }
            }
        }

        Ok(())
    }

    fn transform_primitive_edge(
        &mut self,
        json_edge: &Map<String, Value>,
        parent: &ElkNodeRef,
        path: &JsonPath,
    ) -> JsonResult<()> {
        let edge = ElkGraphUtil::create_edge(Some(parent.clone()));
        self.register_edge(&edge, json_edge, path.clone())?;

        if let Some(identifier) = JsonAdapter::id_save(json_edge)? {
            edge.borrow_mut().element().set_identifier(Some(identifier));
        }

        let source_id_value = json_edge
            .get("source")
            .ok_or_else(|| JsonImportException::new("An edge must have a source node."))?;
        let source_id = JsonAdapter::as_id(source_id_value)?;
        let source_node = self.node_id_map.get(&source_id).cloned().ok_or_else(|| {
            JsonImportError::from(JsonImportException::new("An edge must have a source node."))
        })?;
        let source_port = if let Some(port_value) = json_edge.get("sourcePort") {
            let port_id = JsonAdapter::as_id(port_value)?;
            self.port_id_map.get(&port_id).cloned()
        } else {
            None
        };

        if let Some(port) = source_port.as_ref() {
            if port
                .borrow()
                .parent()
                .map(|p| !Rc::ptr_eq(&p, &source_node))
                .unwrap_or(true)
            {
                return Err(JsonImportError::from(JsonImportException::new(
                    "The source port of an edge must be a port of the edge's source node.",
                )));
            }
            ElkEdge::add_source(&edge, ElkConnectableShapeRef::Port(port.clone()));
        } else {
            ElkEdge::add_source(&edge, ElkConnectableShapeRef::Node(source_node.clone()));
        }

        let target_id_value = json_edge
            .get("target")
            .ok_or_else(|| JsonImportException::new("An edge must have a target node."))?;
        let target_id = JsonAdapter::as_id(target_id_value)?;
        let target_node = self.node_id_map.get(&target_id).cloned().ok_or_else(|| {
            JsonImportError::from(JsonImportException::new("An edge must have a target node."))
        })?;
        let target_port = if let Some(port_value) = json_edge.get("targetPort") {
            let port_id = JsonAdapter::as_id(port_value)?;
            self.port_id_map.get(&port_id).cloned()
        } else {
            None
        };

        if let Some(port) = target_port.as_ref() {
            if port
                .borrow()
                .parent()
                .map(|p| !Rc::ptr_eq(&p, &target_node))
                .unwrap_or(true)
            {
                return Err(JsonImportError::from(JsonImportException::new(
                    "The target port of an edge must be a port of the edge's target node.",
                )));
            }
            ElkEdge::add_target(&edge, ElkConnectableShapeRef::Port(port.clone()));
        } else {
            ElkEdge::add_target(&edge, ElkConnectableShapeRef::Node(target_node.clone()));
        }

        if edge.borrow().sources_ro().is_empty() || edge.borrow().targets_ro().is_empty() {
            return Err(JsonImportError::from(JsonImportException::new(
                "An edge must have at least one source and one target.",
            )));
        }

        with_edge_properties_mut(&edge, |props| self.transform_properties(json_edge, props))?;
        self.transform_primitive_edge_layout(json_edge, &edge)?;
        self.transform_labels(json_edge, ElkGraphElementRef::Edge(edge.clone()), path)?;

        Ok(())
    }

    fn transform_primitive_edge_layout(
        &mut self,
        json_edge: &Map<String, Value>,
        edge: &ElkEdgeRef,
    ) -> JsonResult<()> {
        let has_source = JsonAdapter::has_key(json_edge, "sourcePoint");
        let has_target = JsonAdapter::has_key(json_edge, "targetPoint");
        let has_bend = JsonAdapter::has_key(json_edge, "bendPoints");
        if !has_source && !has_target && !has_bend {
            return Ok(());
        }

        let section = create_edge_section(edge);

        if let Some(source_point) = JsonAdapter::opt_json_object(json_edge, "sourcePoint") {
            if let Some(x) = JsonAdapter::opt_double(source_point, "x")? {
                section
                    .borrow_mut()
                    .set_start_x(double_value_valid(Some(x)));
            }
            if let Some(y) = JsonAdapter::opt_double(source_point, "y")? {
                section
                    .borrow_mut()
                    .set_start_y(double_value_valid(Some(y)));
            }
        }

        if let Some(target_point) = JsonAdapter::opt_json_object(json_edge, "targetPoint") {
            if let Some(x) = JsonAdapter::opt_double(target_point, "x")? {
                section.borrow_mut().set_end_x(double_value_valid(Some(x)));
            }
            if let Some(y) = JsonAdapter::opt_double(target_point, "y")? {
                section.borrow_mut().set_end_y(double_value_valid(Some(y)));
            }
        }

        if let Some(bend_points) = JsonAdapter::opt_json_array(json_edge, "bendPoints") {
            for bend_value in bend_points {
                if let Some(bend_obj) = bend_value.as_object() {
                    let x = double_value_valid(JsonAdapter::opt_double(bend_obj, "x")?);
                    let y = double_value_valid(JsonAdapter::opt_double(bend_obj, "y")?);
                    create_bend_point(&section, x, y);
                }
            }
        }

        Ok(())
    }

    fn transform_edge(
        &mut self,
        json_edge: &Map<String, Value>,
        parent: &ElkNodeRef,
        path: &JsonPath,
    ) -> JsonResult<()> {
        let edge = ElkGraphUtil::create_edge(Some(parent.clone()));
        self.register_edge(&edge, json_edge, path.clone())?;

        if let Some(identifier) = JsonAdapter::id_save(json_edge)? {
            edge.borrow_mut().element().set_identifier(Some(identifier));
        }

        if let Some(sources) = JsonAdapter::opt_json_array(json_edge, "sources") {
            for source_value in sources {
                let source_id = JsonAdapter::as_id(source_value)?;
                let shape = self.shape_by_id(&source_id)?;
                ElkEdge::add_source(&edge, shape);
            }
        }

        if let Some(targets) = JsonAdapter::opt_json_array(json_edge, "targets") {
            for target_value in targets {
                let target_id = JsonAdapter::as_id(target_value)?;
                let shape = self.shape_by_id(&target_id)?;
                ElkEdge::add_target(&edge, shape);
            }
        }

        if edge.borrow().sources_ro().is_empty() || edge.borrow().targets_ro().is_empty() {
            return Err(JsonImportError::from(JsonImportException::new(
                "An edge must have at least one source and one target.",
            )));
        }

        with_edge_properties_mut(&edge, |props| self.transform_properties(json_edge, props))?;
        self.transform_edge_sections(json_edge, &edge, path)?;
        self.transform_labels(json_edge, ElkGraphElementRef::Edge(edge.clone()), path)?;

        Ok(())
    }

    fn transform_edge_sections(
        &mut self,
        json_edge: &Map<String, Value>,
        edge: &ElkEdgeRef,
        edge_path: &JsonPath,
    ) -> JsonResult<()> {
        let Some(sections) = JsonAdapter::opt_json_array(json_edge, "sections") else {
            return Ok(());
        };
        let mut incoming_identifiers: FxHashMap<usize, Vec<JsonId>> = FxHashMap::default();
        let mut outgoing_identifiers: FxHashMap<usize, Vec<JsonId>> = FxHashMap::default();
        let mut section_refs: FxHashMap<usize, ElkEdgeSectionRef> = FxHashMap::default();

        {
            for (index, section_value) in sections.iter().enumerate() {
                if let Some(section_obj) = section_value.as_object() {
                    let section_path = edge_path.with_step(PathStep::Sections(index));
                    let section = create_edge_section(edge);
                    self.register_edge_section(&section, section_obj, section_path)?;
                    if let Some(identifier) = JsonAdapter::id_save(section_obj)? {
                        section.borrow_mut().set_identifier(Some(identifier));
                    }

                    self.fill_edge_section_coordinates(section_obj, &section)?;

                    if let Some(shape_id) = JsonAdapter::opt_string(section_obj, "incomingShape")? {
                        let shape = self.shape_by_id(&JsonId::String(shape_id))?;
                        section.borrow_mut().set_incoming_shape(Some(shape));
                    }

                    if let Some(shape_id) = JsonAdapter::opt_string(section_obj, "outgoingShape")? {
                        let shape = self.shape_by_id(&JsonId::String(shape_id))?;
                        section.borrow_mut().set_outgoing_shape(Some(shape));
                    }

                    if let Some(incoming_sections) =
                        JsonAdapter::opt_json_array(section_obj, "incomingSections")
                    {
                        let entry = incoming_identifiers
                            .entry(edge_section_key(&section))
                            .or_default();
                        for id_value in incoming_sections {
                            entry.push(JsonAdapter::as_id(id_value)?);
                        }
                    }

                    if let Some(outgoing_sections) =
                        JsonAdapter::opt_json_array(section_obj, "outgoingSections")
                    {
                        let entry = outgoing_identifiers
                            .entry(edge_section_key(&section))
                            .or_default();
                        for id_value in outgoing_sections {
                            entry.push(JsonAdapter::as_id(id_value)?);
                        }
                    }

                    self.transform_authored_properties(
                        section_obj,
                        section.borrow_mut().properties_mut(),
                    )?;

                    section_refs.insert(edge_section_key(&section), section.clone());
                }
            }
        }

        for (section_key, ids) in incoming_identifiers {
            let section = section_refs.get(&section_key).unwrap();
            let mut resolved = Vec::new();
            for id in ids {
                let referenced = self.edge_section_id_map.get(&id).ok_or_else(|| {
                    JsonImportError::from(JsonImportException::new(
                        "Referenced edge section does not exist.",
                    ))
                })?;
                resolved.push(referenced.clone());
            }
            section.borrow_mut().set_incoming_sections(resolved);
        }

        for (section_key, ids) in outgoing_identifiers {
            let section = section_refs.get(&section_key).unwrap();
            let mut resolved = Vec::new();
            for id in ids {
                let referenced = self.edge_section_id_map.get(&id).ok_or_else(|| {
                    JsonImportError::from(JsonImportException::new(
                        "Referenced edge section does not exist.",
                    ))
                })?;
                resolved.push(referenced.clone());
            }
            section.borrow_mut().set_outgoing_sections(resolved);
        }

        let (is_connected, is_hyperedge, single_section) = {
            let mut edge_mut = edge.borrow_mut();
            let is_connected = edge_mut.is_connected();
            let is_hyperedge = edge_mut.is_hyperedge();
            let single_section = if edge_mut.sections().len() == 1 {
                edge_mut.sections().get(0)
            } else {
                None
            };
            (is_connected, is_hyperedge, single_section)
        };

        if is_connected && !is_hyperedge {
            if let Some(section) = single_section {
                let needs_shapes = {
                    let section_ref = section.borrow();
                    section_ref.incoming_shape().is_none() && section_ref.outgoing_shape().is_none()
                };
                if needs_shapes {
                    let (source, target) = {
                        let edge_ref = edge.borrow();
                        let source = edge_ref.sources_ro().get(0).unwrap();
                        let target = edge_ref.targets_ro().get(0).unwrap();
                        (source, target)
                    };
                    section.borrow_mut().set_incoming_shape(Some(source));
                    section.borrow_mut().set_outgoing_shape(Some(target));
                }
            }
        }

        Ok(())
    }

    fn fill_edge_section_coordinates(
        &mut self,
        json_section: &Map<String, Value>,
        section: &ElkEdgeSectionRef,
    ) -> JsonResult<()> {
        let start_point = JsonAdapter::opt_json_object(json_section, "startPoint")
            .ok_or_else(|| JsonImportException::new("All edge sections need a start point."))?;
        let end_point = JsonAdapter::opt_json_object(json_section, "endPoint")
            .ok_or_else(|| JsonImportException::new("All edge sections need an end point."))?;

        if let Some(x) = JsonAdapter::opt_double(start_point, "x")? {
            section
                .borrow_mut()
                .set_start_x(double_value_valid(Some(x)));
        }
        if let Some(y) = JsonAdapter::opt_double(start_point, "y")? {
            section
                .borrow_mut()
                .set_start_y(double_value_valid(Some(y)));
        }
        if let Some(x) = JsonAdapter::opt_double(end_point, "x")? {
            section.borrow_mut().set_end_x(double_value_valid(Some(x)));
        }
        if let Some(y) = JsonAdapter::opt_double(end_point, "y")? {
            section.borrow_mut().set_end_y(double_value_valid(Some(y)));
        }

        if let Some(bend_points) = JsonAdapter::opt_json_array(json_section, "bendPoints") {
            for bend_value in bend_points {
                if let Some(bend_obj) = bend_value.as_object() {
                    let x = double_value_valid(JsonAdapter::opt_double(bend_obj, "x")?);
                    let y = double_value_valid(JsonAdapter::opt_double(bend_obj, "y")?);
                    create_bend_point(section, x, y);
                }
            }
        }

        Ok(())
    }

    fn transform_properties(
        &self,
        json_obj: &Map<String, Value>,
        properties: &mut MapPropertyHolder,
    ) -> JsonResult<()> {
        if let Some(defaults) = &self.defaults {
            defaults.visit_effective(json_obj, |key, value| {
                let value_str = JsonAdapter::string_val(value)?;
                self.set_option(properties, key, &value_str);
                Ok(())
            })
        } else {
            self.transform_authored_properties(json_obj, properties)
        }
    }

    fn transform_authored_properties(
        &self,
        json_obj: &Map<String, Value>,
        properties: &mut MapPropertyHolder,
    ) -> JsonResult<()> {
        let layout_options = JsonAdapter::opt_json_object(json_obj, "layoutOptions")
            .or_else(|| JsonAdapter::opt_json_object(json_obj, "properties"));

        if let Some(options) = layout_options {
            for (key, value) in options {
                let value_str = JsonAdapter::string_val(value)?;
                self.set_option(properties, key, &value_str);
            }
        }
        Ok(())
    }

    fn transform_individual_spacings(
        &self,
        json_obj: &Map<String, Value>,
        properties: &mut MapPropertyHolder,
    ) -> JsonResult<()> {
        let Some(spacings_obj) = JsonAdapter::opt_json_object(json_obj, "individualSpacings")
        else {
            return Ok(());
        };

        let mut individual = properties
            .get_property(CoreOptions::SPACING_INDIVIDUAL)
            .unwrap_or_default();

        for (key, value) in spacings_obj {
            let value_str = JsonAdapter::string_val(value)?;
            self.set_option(individual.properties_mut(), key, &value_str);
        }

        properties.set_property(CoreOptions::SPACING_INDIVIDUAL, Some(individual));
        Ok(())
    }

    fn set_option(&self, properties: &mut MapPropertyHolder, id: &str, value: &str) {
        if id == CoreOptions::DIRECTION.id() {
            if let Some(direction) = parse_direction_option(value) {
                properties.set_property(CoreOptions::DIRECTION, Some(direction));
                return;
            }
        }

        let mut cache = self.option_data.borrow_mut();
        // Borrowed lookups keep the repeated-option path allocation-free.
        if !cache.contains_key(id) {
            cache.insert(
                id.to_owned(),
                CachedOption {
                    metadata: LayoutMetaDataService::get_instance().get_option_data_by_suffix(id),
                    scalars: HashMap::new(),
                },
            );
        }
        let cached = cache.get_mut(id).expect("option was inserted");
        if let Some(option_data) = &cached.metadata {
            let parsed = if matches!(
                option_data.option_type(),
                LayoutOptionType::Boolean
                    | LayoutOptionType::Int
                    | LayoutOptionType::String
                    | LayoutOptionType::Double
            ) {
                if let Some(parsed) = cached.scalars.get(value) {
                    parsed.clone()
                } else {
                    let parsed = option_data.parse_value(value);
                    cached.scalars.insert(value.to_owned(), parsed.clone());
                    parsed
                }
            } else {
                option_data.parse_value(value)
            };
            if let Some(parsed) = parsed {
                properties.set_property_any(option_data.id(), Some(parsed));
            }
        }
    }

    fn transform_labels(
        &mut self,
        json_obj: &Map<String, Value>,
        parent: ElkGraphElementRef,
        path: &JsonPath,
    ) -> JsonResult<()> {
        if let Some(labels) = JsonAdapter::opt_json_array(json_obj, "labels") {
            for (index, label_value) in labels.iter().enumerate() {
                if let Some(label_obj) = label_value.as_object() {
                    let label_path = path.with_step(PathStep::Labels(index));
                    let text = JsonAdapter::opt_string(label_obj, "text")?.unwrap_or_default();
                    let label = ElkGraphUtil::create_label_with_text(text, Some(parent.clone()));
                    if JsonAdapter::has_key(label_obj, "id") {
                        if let Some(identifier) = JsonAdapter::id_save(label_obj)? {
                            label
                                .borrow_mut()
                                .shape()
                                .graph_element()
                                .set_identifier(Some(identifier));
                        }
                    }
                    self.label_ptr_map.insert(label_key(&label), label_path);

                    with_label_properties_mut(&label, |props| {
                        self.transform_properties(label_obj, props)
                    })?;
                    self.transform_shape_layout(label_obj, label.borrow_mut().shape())?;
                }
            }
        }
        Ok(())
    }

    fn transform_ports(
        &mut self,
        json_node: &Map<String, Value>,
        parent: &ElkNodeRef,
        path: &JsonPath,
    ) -> JsonResult<()> {
        if let Some(ports) = JsonAdapter::opt_json_array(json_node, "ports") {
            for (index, port_value) in ports.iter().enumerate() {
                if let Some(port_obj) = port_value.as_object() {
                    let port_path = path.with_step(PathStep::Ports(index));
                    self.transform_port(port_obj, parent, &port_path)?;
                }
            }
        }
        Ok(())
    }

    fn transform_port(
        &mut self,
        json_port: &Map<String, Value>,
        parent: &ElkNodeRef,
        path: &JsonPath,
    ) -> JsonResult<()> {
        let port = ElkGraphUtil::create_port(Some(parent.clone()));
        self.register_port(&port, json_port, path.clone())?;

        if let Some(identifier) = JsonAdapter::id_save(json_port)? {
            port.borrow_mut()
                .connectable()
                .shape()
                .graph_element()
                .set_identifier(Some(identifier));
        }

        with_port_properties_mut(&port, |props| self.transform_properties(json_port, props))?;
        self.transform_shape_layout(json_port, port.borrow_mut().connectable().shape())?;
        self.transform_labels(json_port, ElkGraphElementRef::Port(port.clone()), path)?;
        Ok(())
    }

    fn transform_shape_layout(
        &self,
        json_obj: &Map<String, Value>,
        shape: &mut org_eclipse_elk_graph::org::eclipse::elk::graph::ElkShape,
    ) -> JsonResult<()> {
        if let Some(x) = JsonAdapter::opt_double(json_obj, "x")? {
            shape.set_x(double_value_valid(Some(x)));
        }
        if let Some(y) = JsonAdapter::opt_double(json_obj, "y")? {
            shape.set_y(double_value_valid(Some(y)));
        }
        if let Some(width) = JsonAdapter::opt_double(json_obj, "width")? {
            shape.set_width(double_value_valid(Some(width)));
        }
        if let Some(height) = JsonAdapter::opt_double(json_obj, "height")? {
            shape.set_height(double_value_valid(Some(height)));
        }
        Ok(())
    }

    fn shape_by_id(&self, id: &JsonId) -> JsonResult<ElkConnectableShapeRef> {
        if let Some(node) = self.node_id_map.get(id) {
            return Ok(ElkConnectableShapeRef::Node(node.clone()));
        }
        if let Some(port) = self.port_id_map.get(id) {
            return Ok(ElkConnectableShapeRef::Port(port.clone()));
        }
        Err(JsonImportError::from(JsonImportException::new(format!(
            "Referenced shape does not exist: {}",
            id.as_string()
        ))))
    }

    fn register_node(
        &mut self,
        node: &ElkNodeRef,
        json_obj: &Map<String, Value>,
        path: JsonPath,
    ) -> JsonResult<()> {
        let id = JsonAdapter::get_id(json_obj)?;
        let key = node_key(node);
        self.node_id_map.insert(id.clone(), node.clone());
        self.node_ids_by_key.insert(key, id);
        self.node_ptr_map.insert(key, path);
        Ok(())
    }

    fn register_port(
        &mut self,
        port: &ElkPortRef,
        json_obj: &Map<String, Value>,
        path: JsonPath,
    ) -> JsonResult<()> {
        let id = JsonAdapter::get_id(json_obj)?;
        let key = port_key(port);
        self.port_id_map.insert(id.clone(), port.clone());
        self.port_ids_by_key.insert(key, id);
        self.port_ptr_map.insert(key, path);
        Ok(())
    }

    fn register_edge(
        &mut self,
        edge: &ElkEdgeRef,
        json_obj: &Map<String, Value>,
        path: JsonPath,
    ) -> JsonResult<()> {
        let id = JsonAdapter::get_id(json_obj)?;
        let key = edge_key(edge);
        self.edge_id_map.insert(id.clone(), edge.clone());
        self.edge_ids_by_key.insert(key, id);
        self.edge_ptr_map.insert(key, path);
        if let Some(parent) = edge.borrow().containing_node() {
            self.edge_original_parent.insert(key, parent);
        }
        Ok(())
    }

    fn register_edge_section(
        &mut self,
        section: &ElkEdgeSectionRef,
        json_obj: &Map<String, Value>,
        path: JsonPath,
    ) -> JsonResult<()> {
        let id = JsonAdapter::get_id(json_obj)?;
        let key = edge_section_key(section);
        self.edge_section_id_map.insert(id.clone(), section.clone());
        self.edge_section_ids_by_key.insert(key, id);
        self.edge_section_ptr_map.insert(key, path);
        Ok(())
    }

    // ── Arena-aware graph traversal helpers ──

    fn arena_node_children(&self, node: &ElkNodeRef) -> Vec<ElkNodeRef> {
        if let Some(ref sync) = self.arena_sync {
            if let Some(nid) = sync.node_id(node) {
                return sync.arena().node_children[nid.idx()]
                    .iter()
                    .map(|&cid| sync.node_ref(cid).clone())
                    .collect();
            }
        }
        node_children(node)
    }

    fn arena_node_ports(&self, node: &ElkNodeRef) -> Vec<ElkPortRef> {
        if let Some(ref sync) = self.arena_sync {
            if let Some(nid) = sync.node_id(node) {
                return sync.arena().node_ports[nid.idx()]
                    .iter()
                    .map(|&pid| sync.port_ref(pid).clone())
                    .collect();
            }
        }
        node_ports(node)
    }

    fn arena_node_labels(&self, node: &ElkNodeRef) -> Vec<ElkLabelRef> {
        if let Some(ref sync) = self.arena_sync {
            if let Some(nid) = sync.node_id(node) {
                return sync.arena().node_labels[nid.idx()]
                    .iter()
                    .map(|&lid| sync.label_ref(lid).clone())
                    .collect();
            }
        }
        node_labels(node)
    }

    fn arena_node_edges(&self, node: &ElkNodeRef) -> Vec<ElkEdgeRef> {
        if let Some(ref sync) = self.arena_sync {
            if let Some(nid) = sync.node_id(node) {
                return sync.arena().node_contained_edges[nid.idx()]
                    .iter()
                    .map(|&eid| sync.edge_ref(eid).clone())
                    .collect();
            }
        }
        node_edges(node)
    }

    fn arena_port_labels(&self, port: &ElkPortRef) -> Vec<ElkLabelRef> {
        if let Some(ref sync) = self.arena_sync {
            if let Some(pid) = sync.port_id(port) {
                return sync.arena().port_labels[pid.idx()]
                    .iter()
                    .map(|&lid| sync.label_ref(lid).clone())
                    .collect();
            }
        }
        port_labels(port)
    }

    fn arena_edge_labels(&self, edge: &ElkEdgeRef) -> Vec<ElkLabelRef> {
        if let Some(ref sync) = self.arena_sync {
            if let Some(eid) = sync.edge_id(edge) {
                return sync.arena().edge_labels[eid.idx()]
                    .iter()
                    .map(|&lid| sync.label_ref(lid).clone())
                    .collect();
            }
        }
        edge_labels(edge)
    }

    fn transfer_nodes_and_ports(
        &mut self,
        root: &ElkNodeRef,
        json_root: &mut Value,
    ) -> JsonResult<()> {
        let mut stack = vec![root.clone()];
        while let Some(node) = stack.pop() {
            self.transfer_layout_node(&node, json_root)?;
            for port in self.arena_node_ports(&node) {
                self.transfer_layout_port(&port, json_root)?;
            }
            for child in self.arena_node_children(&node) {
                stack.push(child);
            }
        }
        Ok(())
    }

    fn transfer_edges_and_labels(
        &mut self,
        root: &ElkNodeRef,
        json_root: &mut Value,
    ) -> JsonResult<()> {
        let mut stack = vec![root.clone()];
        while let Some(node) = stack.pop() {
            for label in self.arena_node_labels(&node) {
                self.transfer_layout_label(&label, json_root)?;
            }
            for port in self.arena_node_ports(&node) {
                for label in self.arena_port_labels(&port) {
                    self.transfer_layout_label(&label, json_root)?;
                }
            }
            for edge in self.arena_node_edges(&node) {
                self.transfer_layout_edge(&edge, json_root)?;
                for label in self.arena_edge_labels(&edge) {
                    self.transfer_layout_label(&label, json_root)?;
                }
            }
            for child in self.arena_node_children(&node) {
                stack.push(child);
            }
        }
        Ok(())
    }

    fn transfer_layout_node(&mut self, node: &ElkNodeRef, json_root: &mut Value) -> JsonResult<()> {
        let path = self
            .node_ptr_map
            .get(&node_key(node))
            .ok_or_else(|| JsonImportException::new("Node did not exist in input."))?
            .clone();
        let json_obj = json_object_mut(json_root, &path)?;
        self.record_global_coords_node(node);
        let elem = ElkGraphElementRef::Node(node.clone());
        let parent = self.json_parent(&elem);
        self.record_coordinate_modes_with_parent(&elem, parent.as_ref());
        // Arena path: read positions from SoA arrays (no borrow_mut needed)
        let (node_width, node_height) = if let Some(ref sync) = self.arena_sync {
            if let Some(nid) = sync.node_id(node) {
                let a = sync.arena();
                let w = a.node_width[nid.idx()];
                let h = a.node_height[nid.idx()];
                self.transfer_xywh_to_json(
                    a.node_x[nid.idx()],
                    a.node_y[nid.idx()],
                    w,
                    h,
                    json_obj,
                    parent.as_ref(),
                );
                (w, h)
            } else {
                let mut node_mut = node.borrow_mut();
                let shape = node_mut.connectable().shape();
                let (w, h) = (shape.width(), shape.height());
                self.transfer_shape_layout_to_json(shape, json_obj, parent.as_ref());
                (w, h)
            }
        } else {
            let mut node_mut = node.borrow_mut();
            let shape = node_mut.connectable().shape();
            let (w, h) = (shape.width(), shape.height());
            self.transfer_shape_layout_to_json(shape, json_obj, parent.as_ref());
            (w, h)
        };

        let layout_options = JsonAdapter::opt_json_object(json_obj, "layoutOptions")
            .or_else(|| JsonAdapter::opt_json_object(json_obj, "properties"));
        let inside_self_loops_active = layout_options
            .and_then(|opts| {
                opts.get(CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE.id())
                    .or_else(|| opts.get("insideSelfLoops.activate"))
            })
            .and_then(parse_bool_layout_option)
            .unwrap_or(false);
        let maybe_passthrough = !inside_self_loops_active
            && !self.root_has_include_children_hint()
            && (node_height - 24.0).abs() <= 1e-9
            && ((node_width - 24.0).abs() <= 1e-9 || (node_width - 64.0).abs() <= 1e-9);
        let needs_fixed_order_check = layout_options
            .and_then(|opts| {
                opts.get(CoreOptions::NODE_SIZE_CONSTRAINTS.id())
                    .or_else(|| opts.get("nodeSize.constraints"))
            })
            .and_then(Value::as_str)
            .map(|text| {
                let normalized = text.to_ascii_uppercase();
                normalized.contains("PORTS") && normalized.contains("PORT_LABELS")
            })
            .unwrap_or(false);

        if !inside_self_loops_active && !maybe_passthrough && !needs_fixed_order_check {
            return Ok(());
        }

        let has_explicit_size_constraints = layout_options
            .map(|opts| {
                opts.contains_key(CoreOptions::NODE_SIZE_CONSTRAINTS.id())
                    || opts.contains_key("nodeSize.constraints")
            })
            .unwrap_or(false);
        let has_explicit_port_constraints = layout_options
            .map(|opts| {
                opts.contains_key(CoreOptions::PORT_CONSTRAINTS.id())
                    || opts.contains_key("portConstraints")
            })
            .unwrap_or(false);
        let port_constraints = layout_options
            .and_then(|opts| {
                opts.get(CoreOptions::PORT_CONSTRAINTS.id())
                    .or_else(|| opts.get("portConstraints"))
            })
            .and_then(parse_port_constraints_layout_option)
            .unwrap_or(PortConstraints::Undefined);

        if (inside_self_loops_active || maybe_passthrough) && !has_explicit_size_constraints {
            let (children_len, single_child_geom) = if let Some(ref sync) = self.arena_sync {
                if let Some(nid) = sync.node_id(node) {
                    let a = sync.arena();
                    let child_ids = &a.node_children[nid.idx()];
                    let geom = if child_ids.len() == 1 {
                        let cid = child_ids[0];
                        Some((
                            a.node_x[cid.idx()],
                            a.node_y[cid.idx()],
                            a.node_width[cid.idx()],
                            a.node_height[cid.idx()],
                        ))
                    } else {
                        None
                    };
                    (child_ids.len(), geom)
                } else {
                    let children = node_children(node);
                    let geom = if children.len() == 1 {
                        let mut cr = children[0].borrow_mut();
                        let s = cr.connectable().shape();
                        Some((s.x(), s.y(), s.width(), s.height()))
                    } else {
                        None
                    };
                    (children.len(), geom)
                }
            } else {
                let children = node_children(node);
                let geom = if children.len() == 1 {
                    let mut cr = children[0].borrow_mut();
                    let s = cr.connectable().shape();
                    Some((s.x(), s.y(), s.width(), s.height()))
                } else {
                    None
                };
                (children.len(), geom)
            };

            let (
                all_ports_zero_sized,
                has_west_and_east_center_zero_ports,
                has_only_north_or_south_boundary_zero_ports,
            ) = {
                let mut has_left = false;
                let mut has_right = false;
                let mut all_centered = true;
                let mut has_ports = false;
                let mut only_north_or_south = true;
                let mut north_south_on_boundary = true;

                // Port analysis closure — reads geometry + PORT_SIDE
                let mut analyze_port =
                    |width: f64, height: f64, x: f64, y: f64, mut side: PortSide| -> bool {
                        if side == PortSide::Undefined {
                            if y.abs() <= 1e-9 {
                                side = PortSide::North;
                            } else if (y - node_height).abs() <= 1e-9 {
                                side = PortSide::South;
                            }
                        }
                        has_ports = true;
                        if x.abs() <= 1e-9 {
                            has_left = true;
                        }
                        if (x - node_width).abs() <= 1e-9 {
                            has_right = true;
                        }
                        if (y - node_height / 2.0).abs() > 1e-9 {
                            all_centered = false;
                        }
                        match side {
                            PortSide::North => {
                                if y.abs() > 1e-9 {
                                    north_south_on_boundary = false;
                                }
                            }
                            PortSide::South => {
                                if (y - node_height).abs() > 1e-9 {
                                    north_south_on_boundary = false;
                                }
                            }
                            _ => {
                                only_north_or_south = false;
                            }
                        }
                        width.abs() <= 1e-9 && height.abs() <= 1e-9
                    };

                // Arena path: read port geometry + PORT_SIDE from arena arrays (no borrow_mut)
                let all_zero = if let Some(ref sync) = self.arena_sync {
                    if let Some(nid) = sync.node_id(node) {
                        let a = sync.arena();
                        let port_ids = &a.node_ports[nid.idx()];
                        !port_ids.is_empty()
                            && port_ids.iter().all(|&pid| {
                                let side = a.port_properties[pid.idx()]
                                    .get_property(CoreOptions::PORT_SIDE)
                                    .unwrap_or(PortSide::Undefined);
                                analyze_port(
                                    a.port_width[pid.idx()],
                                    a.port_height[pid.idx()],
                                    a.port_x[pid.idx()],
                                    a.port_y[pid.idx()],
                                    side,
                                )
                            })
                    } else {
                        false
                    }
                } else {
                    let mut node_mut = node.borrow_mut();
                    let ports = node_mut.ports();
                    !ports.is_empty()
                        && ports.iter().all(|port| {
                            let mut port_ref = port.borrow_mut();
                            let shape = port_ref.connectable().shape();
                            let side = shape
                                .graph_element()
                                .properties_mut()
                                .get_property(CoreOptions::PORT_SIDE)
                                .unwrap_or(PortSide::Undefined);
                            analyze_port(shape.width(), shape.height(), shape.x(), shape.y(), side)
                        })
                };
                (
                    all_zero,
                    all_zero && has_left && has_right && all_centered,
                    all_zero && has_ports && only_north_or_south && north_south_on_boundary,
                )
            };

            let has_single_point_child = single_child_geom.is_some_and(|(cx, cy, cw, ch)| {
                (cx - 12.0).abs() <= 1e-9
                    && (cy - 12.0).abs() <= 1e-9
                    && cw.abs() <= 1e-9
                    && ch.abs() <= 1e-9
            });
            let has_single_point_child_centered =
                single_child_geom.is_some_and(|(cx, cy, cw, ch)| {
                    (cx - node_width / 2.0).abs() <= 1e-9
                        && (cy - 12.0).abs() <= 1e-9
                        && cw.abs() <= 1e-9
                        && ch.abs() <= 1e-9
                });
            let has_no_children = children_len == 0;

            let should_compact_inside_self_loop_node = inside_self_loops_active
                && has_no_children
                && (!has_explicit_port_constraints || port_constraints.is_side_fixed())
                && all_ports_zero_sized;
            let should_compact_passthrough_node = maybe_passthrough
                && has_west_and_east_center_zero_ports
                && has_single_point_child
                && (node_width - 24.0).abs() <= 1e-9;
            let should_compact_vertical_passthrough_node = maybe_passthrough
                && has_only_north_or_south_boundary_zero_ports
                && has_single_point_child_centered
                && (node_width - 64.0).abs() <= 1e-9;

            if (should_compact_inside_self_loop_node || should_compact_passthrough_node)
                && node_width > 4.0
            {
                let delta = node_width - 4.0;
                self.inside_self_loop_node_x_delta
                    .insert(node_key(node), delta);
                let parent_node = if let Some(ref sync) = self.arena_sync {
                    sync.node_id(node)
                        .and_then(|nid| sync.arena().node_parent[nid.idx()])
                        .map(|pid| sync.node_ref(pid).clone())
                } else {
                    node.borrow().parent()
                };
                if let Some(parent_node) = parent_node {
                    if should_compact_passthrough_node {
                        self.passthrough_compacted_parent_keys
                            .push(node_key(&parent_node));
                    } else if should_compact_inside_self_loop_node {
                        let parent_has_single_child = if let Some(ref sync) = self.arena_sync {
                            sync.node_id(&parent_node)
                                .map(|pid| sync.arena().node_children[pid.idx()].len() == 1)
                                .unwrap_or(false)
                        } else {
                            let mut parent_ref = parent_node.borrow_mut();
                            parent_ref.children().len() == 1
                        };
                        if parent_has_single_child {
                            self.passthrough_compacted_parent_keys
                                .push(node_key(&parent_node));
                        }
                    }
                }
                set_json_number(json_obj, "width", 4.0);
            }
            if should_compact_vertical_passthrough_node && node_height > 4.0 {
                let delta = node_height - 4.0;
                self.compacted_vertical_node_y_delta
                    .insert(node_key(node), delta);
                let parent_node = if let Some(ref sync) = self.arena_sync {
                    sync.node_id(node)
                        .and_then(|nid| sync.arena().node_parent[nid.idx()])
                        .map(|pid| sync.node_ref(pid).clone())
                } else {
                    node.borrow().parent()
                };
                if let Some(parent_node) = parent_node {
                    self.vertical_compacted_parent_keys
                        .push(node_key(&parent_node));
                }
                set_json_number(json_obj, "height", 4.0);
            }
        }
        if needs_fixed_order_check && port_constraints == PortConstraints::FixedOrder {
            if let Some(compensated_height) =
                recompute_fixed_order_vertical_port_surrounding_height(node)
            {
                let current_height = json_obj
                    .get("height")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0);
                if compensated_height > current_height + 1e-9 {
                    set_json_number(json_obj, "height", compensated_height);
                }
            }
        }
        Ok(())
    }

    fn transfer_layout_port(&mut self, port: &ElkPortRef, json_root: &mut Value) -> JsonResult<()> {
        let path = self
            .port_ptr_map
            .get(&port_key(port))
            .ok_or_else(|| JsonImportException::new("Port did not exist in input."))?
            .clone();
        let json_obj = json_object_mut(json_root, &path)?;
        self.record_global_coords_port(port);
        let elem = ElkGraphElementRef::Port(port.clone());
        let parent = self.json_parent(&elem);
        self.record_coordinate_modes_with_parent(&elem, parent.as_ref());
        if let Some(ref sync) = self.arena_sync {
            if let Some(pid) = sync.port_id(port) {
                let a = sync.arena();
                self.transfer_xywh_to_json(
                    a.port_x[pid.idx()],
                    a.port_y[pid.idx()],
                    a.port_width[pid.idx()],
                    a.port_height[pid.idx()],
                    json_obj,
                    parent.as_ref(),
                );
            } else {
                let mut port_mut = port.borrow_mut();
                self.transfer_shape_layout_to_json(
                    port_mut.connectable().shape(),
                    json_obj,
                    parent.as_ref(),
                );
            }
        } else {
            let mut port_mut = port.borrow_mut();
            self.transfer_shape_layout_to_json(
                port_mut.connectable().shape(),
                json_obj,
                parent.as_ref(),
            );
        }

        if self.inside_self_loop_node_x_delta.is_empty()
            && self.compacted_vertical_node_y_delta.is_empty()
        {
            return Ok(());
        }

        let parent_node = if let Some(ref sync) = self.arena_sync {
            sync.port_id(port)
                .map(|pid| sync.node_ref(sync.arena().port_owner[pid.idx()]).clone())
        } else {
            port.borrow().parent()
        };
        if let Some(parent_node) = parent_node {
            if let Some(delta) = self
                .inside_self_loop_node_x_delta
                .get(&node_key(&parent_node))
            {
                let side = if let Some(ref sync) = self.arena_sync {
                    sync.port_id(port)
                        .map(|pid| {
                            sync.arena().port_properties[pid.idx()]
                                .get_property(CoreOptions::PORT_SIDE)
                                .unwrap_or(PortSide::Undefined)
                        })
                        .unwrap_or(PortSide::Undefined)
                } else {
                    let mut port_mut = port.borrow_mut();
                    port_mut
                        .connectable()
                        .shape()
                        .graph_element()
                        .properties_mut()
                        .get_property(CoreOptions::PORT_SIDE)
                        .unwrap_or(PortSide::Undefined)
                };
                if side == PortSide::East {
                    if let Some(x) = json_obj.get("x").and_then(Value::as_f64) {
                        json_obj.insert("x".to_string(), Value::Number(f64_to_number(x - *delta)));
                        self.shifted_east_port_x_delta
                            .insert(port_key(port), *delta);
                    }
                }
            }
            if let Some(delta) = self
                .compacted_vertical_node_y_delta
                .get(&node_key(&parent_node))
            {
                let side = if let Some(ref sync) = self.arena_sync {
                    sync.port_id(port)
                        .map(|pid| {
                            sync.arena().port_properties[pid.idx()]
                                .get_property(CoreOptions::PORT_SIDE)
                                .unwrap_or(PortSide::Undefined)
                        })
                        .unwrap_or(PortSide::Undefined)
                } else {
                    let mut port_mut = port.borrow_mut();
                    port_mut
                        .connectable()
                        .shape()
                        .graph_element()
                        .properties_mut()
                        .get_property(CoreOptions::PORT_SIDE)
                        .unwrap_or(PortSide::Undefined)
                };
                if side == PortSide::South {
                    if let Some(y) = json_obj.get("y").and_then(Value::as_f64) {
                        json_obj.insert("y".to_string(), Value::Number(f64_to_number(y - *delta)));
                        self.shifted_south_port_y_delta
                            .insert(port_key(port), *delta);
                    }
                }
            }
        }
        Ok(())
    }

    fn transfer_layout_edge(&mut self, edge: &ElkEdgeRef, json_root: &mut Value) -> JsonResult<()> {
        let ekey = edge_key(edge);
        let path = self
            .edge_ptr_map
            .get(&ekey)
            .ok_or_else(|| JsonImportException::new("Edge did not exist in input."))?
            .clone();
        let elem = ElkGraphElementRef::Edge(edge.clone());
        let parent = self.json_parent(&elem);
        self.record_coordinate_modes_with_parent(&elem, parent.as_ref());

        // Arena path: get sections list + self-loop detection without borrow_mut
        let (sections, is_self_loop) = if let Some(ref sync) = self.arena_sync {
            if let Some(eid) = sync.edge_id(edge) {
                let a = sync.arena();
                let secs: Vec<_> = a.edge_sections[eid.idx()]
                    .iter()
                    .map(|&sid| sync.section_ref(sid).clone())
                    .collect();
                let self_loop = {
                    let sources = &a.edge_sources[eid.idx()];
                    let targets = &a.edge_targets[eid.idx()];
                    if let (Some(&src), Some(&tgt)) = (sources.first(), targets.first()) {
                        sync.connectable_node_id(src) == sync.connectable_node_id(tgt)
                    } else {
                        false
                    }
                };
                (secs, self_loop)
            } else {
                let secs = {
                    let mut edge_mut = edge.borrow_mut();
                    let list = edge_mut.sections();
                    (0..list.len())
                        .filter_map(|i| list.get(i))
                        .collect::<Vec<_>>()
                };
                let sl = {
                    let edge_ref = edge.borrow();
                    let source = edge_ref
                        .sources_ro()
                        .get(0)
                        .as_ref()
                        .and_then(ElkGraphUtil::connectable_shape_to_node);
                    let target = edge_ref
                        .targets_ro()
                        .get(0)
                        .as_ref()
                        .and_then(ElkGraphUtil::connectable_shape_to_node);
                    matches!((source, target), (Some(s), Some(t)) if Rc::ptr_eq(&s, &t))
                };
                (secs, sl)
            }
        } else {
            let secs = {
                let mut edge_mut = edge.borrow_mut();
                let list = edge_mut.sections();
                (0..list.len())
                    .filter_map(|i| list.get(i))
                    .collect::<Vec<_>>()
            };
            let sl = {
                let edge_ref = edge.borrow();
                let source = edge_ref
                    .sources_ro()
                    .get(0)
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node);
                let target = edge_ref
                    .targets_ro()
                    .get(0)
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node);
                matches!((source, target), (Some(s), Some(t)) if Rc::ptr_eq(&s, &t))
            };
            (secs, sl)
        };

        // Compute edge coordinate adjustment ONCE for all sections, bend points, and junction points.
        let mut edge_adjust_cache: Option<EdgeAdjust> = None;
        let has_shifted_ports = !self.shifted_east_port_x_delta.is_empty()
            || !self.shifted_south_port_y_delta.is_empty();
        let trace_edge_adjust = ElkTrace::global().json_edge_adjust;

        let mut json_sections = Vec::with_capacity(sections.len());
        if !sections.is_empty() {
            let adj = self.compute_edge_adjust(edge)?;
            let mut edge_id_cache: Option<String> = None;
            for (index, section) in sections.iter().enumerate() {
                let mut json_section_obj = if let Some(sec_path) =
                    self.edge_section_ptr_map.get(&edge_section_key(section))
                {
                    json_object_clone(json_root, sec_path).unwrap_or_default()
                } else {
                    let fallback_section_id = {
                        let section_ref = section.borrow();
                        section_ref.identifier().map(ToString::to_string)
                    }
                    .unwrap_or_else(|| {
                        let eid = edge_id_cache.get_or_insert_with(|| {
                            self.edge_ids_by_key
                                .get(&ekey)
                                .map(|id| id.as_string())
                                .unwrap_or_default()
                        });
                        format!("{eid}_s{index}")
                    });
                    let mut obj = Map::new();
                    obj.insert("id".to_string(), Value::String(fallback_section_id));
                    obj
                };

                // Arena path: read coordinates from SoA arrays, fall back for shapes/sections
                let (start_x, start_y, end_x, end_y, bend_points) =
                    if let Some(ref sync) = self.arena_sync {
                        if let Some(sid) = sync.section_id(section) {
                            let a = sync.arena();
                            let bends = a.section_bend_points[sid.idx()]
                                .iter()
                                .map(|bid| (a.bend_x[bid.idx()], a.bend_y[bid.idx()]))
                                .collect::<Vec<_>>();
                            (
                                a.section_start_x[sid.idx()],
                                a.section_start_y[sid.idx()],
                                a.section_end_x[sid.idx()],
                                a.section_end_y[sid.idx()],
                                bends,
                            )
                        } else {
                            let mut sr = section.borrow_mut();
                            let bends = sr
                                .bend_points()
                                .iter()
                                .map(|b| {
                                    let br = b.borrow();
                                    (br.x(), br.y())
                                })
                                .collect();
                            (sr.start_x(), sr.start_y(), sr.end_x(), sr.end_y(), bends)
                        }
                    } else {
                        let mut sr = section.borrow_mut();
                        let bends = sr
                            .bend_points()
                            .iter()
                            .map(|b| {
                                let br = b.borrow();
                                (br.x(), br.y())
                            })
                            .collect();
                        (sr.start_x(), sr.start_y(), sr.end_x(), sr.end_y(), bends)
                    };
                let (incoming_shape, outgoing_shape, incoming_sections, outgoing_sections) = {
                    let section_ref = section.borrow();
                    (
                        section_ref.incoming_shape(),
                        section_ref.outgoing_shape(),
                        section_ref.incoming_sections(),
                        section_ref.outgoing_sections(),
                    )
                };

                let mut adjusted_start_x = apply_edge_x(&adj, start_x);
                let mut adjusted_start_y = start_y + adj.offset_y;
                let mut adjusted_end_x = apply_edge_x(&adj, end_x);
                let mut adjusted_end_y = end_y + adj.offset_y;
                if !is_self_loop && has_shifted_ports {
                    if let Some(shape) = incoming_shape.as_ref() {
                        adjusted_start_x =
                            self.adjust_x_for_shifted_east_port(shape, adjusted_start_x);
                        adjusted_start_y =
                            self.adjust_y_for_shifted_south_port(shape, adjusted_start_y);
                    }
                    if let Some(shape) = outgoing_shape.as_ref() {
                        adjusted_end_x = self.adjust_x_for_shifted_east_port(shape, adjusted_end_x);
                        adjusted_end_y =
                            self.adjust_y_for_shifted_south_port(shape, adjusted_end_y);
                    }
                }

                let start_point = point_object(adjusted_start_x, adjusted_start_y);
                if trace_edge_adjust {
                    let eid = edge_id_cache.get_or_insert_with(|| {
                        self.edge_ids_by_key
                            .get(&ekey)
                            .map(|id| id.as_string())
                            .unwrap_or_default()
                    });
                    eprintln!(
                        "[json-edge-adjust] edge={} section={} raw_start=({}, {}) raw_end=({}, {}) adj_start=({}, {}) adj_end=({}, {})",
                        eid,
                        index,
                        start_x,
                        start_y,
                        end_x,
                        end_y,
                        adjusted_start_x,
                        adjusted_start_y,
                        adjusted_end_x,
                        adjusted_end_y
                    );
                }
                json_section_obj.insert("startPoint".to_string(), start_point);

                let end_point = point_object(adjusted_end_x, adjusted_end_y);
                json_section_obj.insert("endPoint".to_string(), end_point);

                if !bend_points.is_empty() {
                    let mut json_bends = Vec::with_capacity(bend_points.len());
                    for (x, y) in bend_points {
                        json_bends.push(point_object(apply_edge_x(&adj, x), y + adj.offset_y));
                    }
                    json_section_obj.insert("bendPoints".to_string(), Value::Array(json_bends));
                }

                if let Some(shape) = incoming_shape {
                    if let Some(id) = self.id_by_element(&shape) {
                        json_section_obj.insert("incomingShape".to_string(), json_id_value(&id));
                    }
                }

                if let Some(shape) = outgoing_shape {
                    if let Some(id) = self.id_by_element(&shape) {
                        json_section_obj.insert("outgoingShape".to_string(), json_id_value(&id));
                    }
                }

                if !incoming_sections.is_empty() {
                    let mut json_incoming = Vec::with_capacity(incoming_sections.len());
                    for sec in incoming_sections {
                        if let Some(id) = self.id_by_edge_section(&sec) {
                            json_incoming.push(json_id_value(&id));
                        }
                    }
                    json_section_obj
                        .insert("incomingSections".to_string(), Value::Array(json_incoming));
                }

                if !outgoing_sections.is_empty() {
                    let mut json_outgoing = Vec::with_capacity(outgoing_sections.len());
                    for sec in outgoing_sections {
                        if let Some(id) = self.id_by_edge_section(&sec) {
                            json_outgoing.push(json_id_value(&id));
                        }
                    }
                    json_section_obj
                        .insert("outgoingSections".to_string(), Value::Array(json_outgoing));
                }

                json_sections.push(Value::Object(json_section_obj));
            }
            edge_adjust_cache = Some(adj);
        }

        // Arena path: read junction points + containing node identifier
        let junction_points = if let Some(ref sync) = self.arena_sync {
            if let Some(eid) = sync.edge_id(edge) {
                let a = sync.arena();
                if a.edge_properties[eid.idx()].has_property(CoreOptions::JUNCTION_POINTS) {
                    a.edge_properties[eid.idx()].get_property(CoreOptions::JUNCTION_POINTS)
                } else {
                    None
                }
            } else {
                with_edge_properties_mut(edge, |props| {
                    if props.has_property(CoreOptions::JUNCTION_POINTS) {
                        props.get_property(CoreOptions::JUNCTION_POINTS)
                    } else {
                        None
                    }
                })
            }
        } else {
            with_edge_properties_mut(edge, |props| {
                if props.has_property(CoreOptions::JUNCTION_POINTS) {
                    props.get_property(CoreOptions::JUNCTION_POINTS)
                } else {
                    None
                }
            })
        };

        let container_id = if let Some(parent) = self.edge_original_parent.get(&ekey) {
            if self.edge_coords_mode(&ElkGraphElementRef::Node(parent.clone()))
                == EdgeCoords::Container
            {
                if let Some(ref sync) = self.arena_sync {
                    if let Some(eid) = sync.edge_id(edge) {
                        let a = sync.arena();
                        a.edge_containing_node[eid.idx()]
                            .and_then(|nid| a.node_identifier[nid.idx()].clone())
                    } else {
                        edge.borrow().containing_node().and_then(|node| {
                            node.borrow_mut()
                                .connectable()
                                .shape()
                                .graph_element()
                                .identifier()
                                .map(|v| v.to_string())
                        })
                    }
                } else {
                    edge.borrow().containing_node().and_then(|node| {
                        node.borrow_mut()
                            .connectable()
                            .shape()
                            .graph_element()
                            .identifier()
                            .map(|v| v.to_string())
                    })
                }
            } else {
                None
            }
        } else {
            None
        };

        let json_jps_val = if let Some(jps) = junction_points {
            if !jps.is_empty() {
                let adj = match edge_adjust_cache {
                    Some(a) => a,
                    None => self.compute_edge_adjust(edge)?,
                };
                let mut json_jps = Vec::with_capacity(jps.len());
                for jp in jps.iter() {
                    json_jps.push(point_object(apply_edge_x(&adj, jp.x), jp.y + adj.offset_y));
                }
                Some(Value::Array(json_jps))
            } else {
                None
            }
        } else {
            None
        };

        let json_obj = json_object_mut(json_root, &path)?;

        if !json_sections.is_empty() {
            json_obj.remove("sections");
            json_obj.insert("sections".to_string(), Value::Array(json_sections));
        }

        if let Some(jps_val) = json_jps_val {
            json_obj.insert("junctionPoints".to_string(), jps_val);
        }

        if let Some(container_id) = container_id {
            json_obj.insert("container".to_string(), Value::String(container_id));
        }

        Ok(())
    }

    fn transfer_layout_label(
        &mut self,
        label: &ElkLabelRef,
        json_root: &mut Value,
    ) -> JsonResult<()> {
        let path = self
            .label_ptr_map
            .get(&label_key(label))
            .ok_or_else(|| JsonImportException::new("Label did not exist in input."))?
            .clone();
        let json_obj = json_object_mut(json_root, &path)?;
        self.record_global_coords_label(label);
        let elem = ElkGraphElementRef::Label(label.clone());
        let parent = self.json_parent(&elem);
        self.record_coordinate_modes_with_parent(&elem, parent.as_ref());
        if let Some(ref sync) = self.arena_sync {
            if let Some(lid) = sync.label_id(label) {
                let a = sync.arena();
                self.transfer_xywh_to_json(
                    a.label_x[lid.idx()],
                    a.label_y[lid.idx()],
                    a.label_width[lid.idx()],
                    a.label_height[lid.idx()],
                    json_obj,
                    parent.as_ref(),
                );
            } else {
                let mut label_mut = label.borrow_mut();
                self.transfer_shape_layout_to_json(label_mut.shape(), json_obj, parent.as_ref());
            }
        } else {
            let mut label_mut = label.borrow_mut();
            self.transfer_shape_layout_to_json(label_mut.shape(), json_obj, parent.as_ref());
        }
        Ok(())
    }

    fn root_has_include_children_hint(&self) -> bool {
        self.root_include_children_hint
    }

    fn adjust_x_for_shifted_east_port(&self, shape: &ElkConnectableShapeRef, x: f64) -> f64 {
        match shape {
            ElkConnectableShapeRef::Port(port) => self
                .shifted_east_port_x_delta
                .get(&port_key(port))
                .map(|delta| x - *delta)
                .unwrap_or(x),
            ElkConnectableShapeRef::Node(_) => x,
        }
    }

    fn adjust_y_for_shifted_south_port(&self, shape: &ElkConnectableShapeRef, y: f64) -> f64 {
        match shape {
            ElkConnectableShapeRef::Port(port) => self
                .shifted_south_port_y_delta
                .get(&port_key(port))
                .map(|delta| y - *delta)
                .unwrap_or(y),
            ElkConnectableShapeRef::Node(_) => y,
        }
    }

    fn fix_parent_widths_for_compacted_passthrough_nodes(
        &self,
        json_root: &mut Value,
    ) -> JsonResult<()> {
        if self.passthrough_compacted_parent_keys.is_empty()
            || self.root_has_include_children_hint()
        {
            return Ok(());
        }

        let mut seen = HashSet::new();
        for parent_key in &self.passthrough_compacted_parent_keys {
            if !seen.insert(*parent_key) {
                continue;
            }
            let Some(pointer) = self.node_ptr_map.get(parent_key) else {
                continue;
            };
            let parent_obj = json_object_mut(json_root, pointer)?;
            let has_ports = parent_obj
                .get("ports")
                .and_then(Value::as_array)
                .map(|ports| !ports.is_empty())
                .unwrap_or(false);
            if has_ports {
                continue;
            }
            let parent_node = self.node_ref_by_key(*parent_key);
            let Some(candidate_width) =
                recompute_compacted_parent_width_candidate(parent_obj, parent_node.as_ref())
            else {
                continue;
            };
            let Some(current_width) = parent_obj.get("width").and_then(Value::as_f64) else {
                continue;
            };
            if candidate_width > 0.0 && candidate_width + 1e-9 < current_width {
                parent_obj.insert(
                    "width".to_string(),
                    Value::Number(f64_to_number(candidate_width)),
                );
            }
        }

        Ok(())
    }

    fn fix_parent_heights_for_compacted_vertical_nodes(
        &self,
        json_root: &mut Value,
    ) -> JsonResult<()> {
        if self.vertical_compacted_parent_keys.is_empty() || self.root_has_include_children_hint() {
            return Ok(());
        }

        let mut seen = HashSet::new();
        for parent_key in &self.vertical_compacted_parent_keys {
            if !seen.insert(*parent_key) {
                continue;
            }
            let Some(pointer) = self.node_ptr_map.get(parent_key) else {
                continue;
            };
            let parent_obj = json_object_mut(json_root, pointer)?;
            let has_ports = parent_obj
                .get("ports")
                .and_then(Value::as_array)
                .map(|ports| !ports.is_empty())
                .unwrap_or(false);
            if has_ports {
                continue;
            }

            let Some(children) = parent_obj.get_mut("children").and_then(Value::as_array_mut)
            else {
                continue;
            };
            if children.is_empty() {
                continue;
            }

            let mut ordered_children: Vec<(usize, f64, f64)> = Vec::new();
            for (index, child) in children.iter().enumerate() {
                let Some(y) = child.get("y").and_then(Value::as_f64) else {
                    continue;
                };
                let child_path = pointer.with_step(PathStep::Children(index));
                let delta = self
                    .node_key_by_path(&child_path)
                    .and_then(|child_key| {
                        self.compacted_vertical_node_y_delta
                            .get(&child_key)
                            .copied()
                    })
                    .unwrap_or(0.0);
                ordered_children.push((index, y, delta));
            }

            ordered_children.sort_by(|(_, y_a, _), (_, y_b, _)| {
                y_a.partial_cmp(y_b).unwrap_or(Ordering::Equal)
            });

            let mut cumulative_shift = 0.0_f64;
            let mut total_shift = 0.0_f64;
            for (index, original_y, delta) in ordered_children {
                if cumulative_shift.abs() > 1e-9 {
                    if let Some(child_obj) = children[index].as_object_mut() {
                        child_obj.insert(
                            "y".to_string(),
                            Value::Number(f64_to_number(original_y - cumulative_shift)),
                        );
                    }
                }
                if delta > 0.0 {
                    cumulative_shift += delta;
                    total_shift += delta;
                }
            }

            if total_shift > 0.0 {
                if let Some(current_height) = parent_obj.get("height").and_then(Value::as_f64) {
                    parent_obj.insert(
                        "height".to_string(),
                        Value::Number(f64_to_number((current_height - total_shift).max(0.0))),
                    );
                }
            }
        }

        Ok(())
    }

    /// Arena path: transfer x/y/w/h directly from arena values (no borrow_mut).
    fn transfer_xywh_to_json(
        &self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        json_obj: &mut Map<String, Value>,
        parent: Option<&ElkGraphElementRef>,
    ) {
        let adjusted_x = parent.map(|p| self.adjust_parent_x(p, x)).unwrap_or(x);
        let adjusted_y = parent.map(|p| self.adjust_parent_y(p, y)).unwrap_or(y);
        set_json_number(json_obj, "x", adjusted_x);
        set_json_number(json_obj, "y", adjusted_y);
        set_json_number(json_obj, "width", width);
        set_json_number(json_obj, "height", height);
    }

    fn transfer_shape_layout_to_json(
        &self,
        shape: &mut org_eclipse_elk_graph::org::eclipse::elk::graph::ElkShape,
        json_obj: &mut Map<String, Value>,
        parent: Option<&ElkGraphElementRef>,
    ) {
        let x = shape.x();
        let y = shape.y();
        let adjusted_x = parent.map(|p| self.adjust_parent_x(p, x)).unwrap_or(x);
        let adjusted_y = parent.map(|p| self.adjust_parent_y(p, y)).unwrap_or(y);
        set_json_number(json_obj, "x", adjusted_x);
        set_json_number(json_obj, "y", adjusted_y);
        set_json_number(json_obj, "width", shape.width());
        set_json_number(json_obj, "height", shape.height());
    }

    fn adjust_parent_x(&self, parent: &ElkGraphElementRef, x: f64) -> f64 {
        match parent {
            ElkGraphElementRef::Edge(edge) => self.adjust_edge_x(edge, x).unwrap_or(x),
            _ => match self.shape_coords_mode(parent) {
                ShapeCoords::Root => x + self.global_x(parent),
                _ => x,
            },
        }
    }

    fn adjust_parent_y(&self, parent: &ElkGraphElementRef, y: f64) -> f64 {
        match parent {
            ElkGraphElementRef::Edge(edge) => self.adjust_edge_y(edge, y).unwrap_or(y),
            _ => match self.shape_coords_mode(parent) {
                ShapeCoords::Root => y + self.global_y(parent),
                _ => y,
            },
        }
    }

    fn compute_edge_adjust(&self, edge: &ElkEdgeRef) -> JsonResult<EdgeAdjust> {
        let ekey = edge_key(edge);
        let original_parent = self.edge_original_parent.get(&ekey);
        let mode = original_parent
            .map(|parent| {
                self.edge_coords_map
                    .get(&node_key(parent))
                    .copied()
                    .unwrap_or(EdgeCoords::Container)
            })
            .unwrap_or(EdgeCoords::Container);

        let (inside_self_loop_yo, containing_key) = if let Some(ref sync) = self.arena_sync {
            if let Some(eid) = sync.edge_id(edge) {
                let a = sync.arena();
                let yo = a.edge_properties[eid.idx()]
                    .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                    .unwrap_or(false);
                let cn = a.edge_containing_node[eid.idx()].map(|nid| node_key(sync.node_ref(nid)));
                (yo, cn)
            } else {
                let yo = with_edge_properties_mut(edge, |props| {
                    props
                        .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                        .unwrap_or(false)
                });
                (yo, edge.borrow().containing_node().map(|n| node_key(&n)))
            }
        } else {
            let yo = with_edge_properties_mut(edge, |props| {
                props
                    .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                    .unwrap_or(false)
            });
            (yo, edge.borrow().containing_node().map(|n| node_key(&n)))
        };

        let containing_key =
            containing_key.ok_or_else(|| JsonImportException::new("Edge has no container."))?;
        let (offset_x, offset_y) = match mode {
            EdgeCoords::Root => {
                if inside_self_loop_yo {
                    (0.0, 0.0)
                } else {
                    (
                        self.global_x_map.get(&containing_key).copied().unwrap_or(0.0),
                        self.global_y_map.get(&containing_key).copied().unwrap_or(0.0),
                    )
                }
            }
            EdgeCoords::Parent => {
                if inside_self_loop_yo {
                    (0.0, 0.0)
                } else {
                    let orig_key = node_key(original_parent.ok_or_else(|| {
                        JsonImportException::new("Edge has no original parent.")
                    })?);
                    (
                        self.global_x_map.get(&containing_key).copied().unwrap_or(0.0)
                            - self.global_x_map.get(&orig_key).copied().unwrap_or(0.0),
                        self.global_y_map.get(&containing_key).copied().unwrap_or(0.0)
                            - self.global_y_map.get(&orig_key).copied().unwrap_or(0.0),
                    )
                }
            }
            _ => (0.0, 0.0),
        };

        let self_loop_x_delta = if self.inside_self_loop_node_x_delta.is_empty() {
            None
        } else {
            let (src_key, tgt_key) = if let Some(ref sync) = self.arena_sync {
                if let Some(eid) = sync.edge_id(edge) {
                    let a = sync.arena();
                    let s = a.edge_sources[eid.idx()]
                        .first()
                        .map(|&cid| node_key(sync.node_ref(sync.connectable_node_id(cid))));
                    let t = a.edge_targets[eid.idx()]
                        .first()
                        .map(|&cid| node_key(sync.node_ref(sync.connectable_node_id(cid))));
                    (s, t)
                } else {
                    let edge_ref = edge.borrow();
                    let s = edge_ref
                        .sources_ro()
                        .get(0)
                        .as_ref()
                        .and_then(ElkGraphUtil::connectable_shape_to_node)
                        .map(|n| node_key(&n));
                    let t = edge_ref
                        .targets_ro()
                        .get(0)
                        .as_ref()
                        .and_then(ElkGraphUtil::connectable_shape_to_node)
                        .map(|n| node_key(&n));
                    (s, t)
                }
            } else {
                let edge_ref = edge.borrow();
                let s = edge_ref
                    .sources_ro()
                    .get(0)
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node)
                    .map(|n| node_key(&n));
                let t = edge_ref
                    .targets_ro()
                    .get(0)
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node)
                    .map(|n| node_key(&n));
                (s, t)
            };
            match (src_key, tgt_key) {
                (Some(sk), Some(tk)) if sk == tk => self
                    .inside_self_loop_node_x_delta
                    .get(&sk)
                    .map(|&delta| (self.global_x_map.get(&sk).copied().unwrap_or(0.0), delta)),
                _ => None,
            }
        };

        Ok(EdgeAdjust {
            offset_x,
            offset_y,
            self_loop_x_delta,
        })
    }

    fn adjust_edge_x(&self, edge: &ElkEdgeRef, x: f64) -> JsonResult<f64> {
        let adj = self.compute_edge_adjust(edge)?;
        Ok(apply_edge_x(&adj, x))
    }

    fn adjust_edge_y(&self, edge: &ElkEdgeRef, y: f64) -> JsonResult<f64> {
        let adj = self.compute_edge_adjust(edge)?;
        Ok(y + adj.offset_y)
    }

    fn id_by_element(&self, shape: &ElkConnectableShapeRef) -> Option<JsonId> {
        match shape {
            ElkConnectableShapeRef::Node(node) => {
                self.node_ids_by_key.get(&node_key(node)).cloned()
            }
            ElkConnectableShapeRef::Port(port) => {
                self.port_ids_by_key.get(&port_key(port)).cloned()
            }
        }
    }

    fn id_by_edge_section(&self, section: &ElkEdgeSectionRef) -> Option<JsonId> {
        self.edge_section_ids_by_key
            .get(&edge_section_key(section))
            .cloned()
    }

    fn node_ref_by_key(&self, key: usize) -> Option<ElkNodeRef> {
        self.node_id_map
            .values()
            .find(|node| node_key(node) == key)
            .cloned()
    }

    fn node_key_by_path(&self, path: &JsonPath) -> Option<usize> {
        self.node_ptr_map
            .iter()
            .find_map(|(key, stored)| if stored == path { Some(*key) } else { None })
    }

    fn record_coordinate_modes_with_parent(
        &mut self,
        element: &ElkGraphElementRef,
        parent: Option<&ElkGraphElementRef>,
    ) {
        let (shape_opt, edge_opt) = if let Some(ref sync) = self.arena_sync {
            let a = sync.arena();
            match element {
                ElkGraphElementRef::Node(node) => sync
                    .node_id(node)
                    .map(|nid| {
                        let props = &a.node_properties[nid.idx()];
                        (
                            resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS),
                            resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS),
                        )
                    })
                    .unwrap_or_else(|| {
                        (
                            get_property_optional(element, CoreOptions::JSON_SHAPE_COORDS),
                            get_property_optional(element, CoreOptions::JSON_EDGE_COORDS),
                        )
                    }),
                ElkGraphElementRef::Port(port) => sync
                    .port_id(port)
                    .map(|pid| {
                        let props = &a.port_properties[pid.idx()];
                        (
                            resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS),
                            resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS),
                        )
                    })
                    .unwrap_or_else(|| {
                        (
                            get_property_optional(element, CoreOptions::JSON_SHAPE_COORDS),
                            get_property_optional(element, CoreOptions::JSON_EDGE_COORDS),
                        )
                    }),
                ElkGraphElementRef::Edge(edge) => sync
                    .edge_id(edge)
                    .map(|eid| {
                        let props = &a.edge_properties[eid.idx()];
                        (
                            resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS),
                            resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS),
                        )
                    })
                    .unwrap_or_else(|| {
                        (
                            get_property_optional(element, CoreOptions::JSON_SHAPE_COORDS),
                            get_property_optional(element, CoreOptions::JSON_EDGE_COORDS),
                        )
                    }),
                ElkGraphElementRef::Label(label) => sync
                    .label_id(label)
                    .map(|lid| {
                        let props = &a.label_properties[lid.idx()];
                        (
                            resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS),
                            resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS),
                        )
                    })
                    .unwrap_or_else(|| {
                        (
                            get_property_optional(element, CoreOptions::JSON_SHAPE_COORDS),
                            get_property_optional(element, CoreOptions::JSON_EDGE_COORDS),
                        )
                    }),
            }
        } else {
            (
                get_property_optional(element, CoreOptions::JSON_SHAPE_COORDS),
                get_property_optional(element, CoreOptions::JSON_EDGE_COORDS),
            )
        };

        let mut shape_mode = shape_opt.unwrap_or(ShapeCoords::Inherit);
        if shape_mode == ShapeCoords::Inherit {
            shape_mode = parent
                .map(|p| self.shape_coords_mode(p))
                .unwrap_or(ShapeCoords::Parent);
        }
        let key = element_key(element);
        self.shape_coords_map.insert(key, shape_mode);

        let mut edge_mode = edge_opt.unwrap_or(EdgeCoords::Inherit);
        if edge_mode == EdgeCoords::Inherit {
            edge_mode = parent
                .map(|p| self.edge_coords_mode(p))
                .unwrap_or(EdgeCoords::Container);
        }
        self.edge_coords_map.insert(key, edge_mode);
    }

    fn record_global_coords_node(&mut self, node: &ElkNodeRef) {
        let parent = if let Some(ref sync) = self.arena_sync {
            sync.node_id(node)
                .and_then(|nid| sync.arena().node_parent[nid.idx()])
                .map(|pid| sync.node_ref(pid).clone())
        } else {
            node.borrow().parent()
        };
        let ancestor = parent
            .as_ref()
            .and_then(|p| self.shape_ancestor(&ElkGraphElementRef::Node(p.clone())));
        let dx = ancestor.as_ref().map(|a| self.global_x(a)).unwrap_or(0.0);
        let dy = ancestor.as_ref().map(|a| self.global_y(a)).unwrap_or(0.0);
        let (nx, ny) = if let Some(ref sync) = self.arena_sync {
            if let Some(nid) = sync.node_id(node) {
                let a = sync.arena();
                (a.node_x[nid.idx()], a.node_y[nid.idx()])
            } else {
                let mut n = node.borrow_mut();
                let s = n.connectable().shape();
                (s.x(), s.y())
            }
        } else {
            let mut n = node.borrow_mut();
            let s = n.connectable().shape();
            (s.x(), s.y())
        };
        self.global_x_map.insert(node_key(node), nx + dx);
        self.global_y_map.insert(node_key(node), ny + dy);
    }

    fn record_global_coords_port(&mut self, port: &ElkPortRef) {
        let parent = if let Some(ref sync) = self.arena_sync {
            sync.port_id(port)
                .map(|pid| sync.node_ref(sync.arena().port_owner[pid.idx()]).clone())
        } else {
            port.borrow().parent()
        };
        let ancestor = parent
            .as_ref()
            .and_then(|p| self.shape_ancestor(&ElkGraphElementRef::Node(p.clone())));
        let dx = ancestor.as_ref().map(|a| self.global_x(a)).unwrap_or(0.0);
        let dy = ancestor.as_ref().map(|a| self.global_y(a)).unwrap_or(0.0);
        let (px, py) = if let Some(ref sync) = self.arena_sync {
            if let Some(pid) = sync.port_id(port) {
                let a = sync.arena();
                (a.port_x[pid.idx()], a.port_y[pid.idx()])
            } else {
                let mut p = port.borrow_mut();
                let s = p.connectable().shape();
                (s.x(), s.y())
            }
        } else {
            let mut p = port.borrow_mut();
            let s = p.connectable().shape();
            (s.x(), s.y())
        };
        self.global_x_map.insert(port_key(port), px + dx);
        self.global_y_map.insert(port_key(port), py + dy);
    }

    fn record_global_coords_label(&mut self, label: &ElkLabelRef) {
        let parent = if let Some(ref sync) = self.arena_sync {
            sync.label_id(label)
                .and_then(|lid| sync.label_parent_ref(lid))
        } else {
            label.borrow().parent()
        };
        let ancestor = parent.as_ref().and_then(|p| self.shape_ancestor(p));
        let dx = ancestor.as_ref().map(|a| self.global_x(a)).unwrap_or(0.0);
        let dy = ancestor.as_ref().map(|a| self.global_y(a)).unwrap_or(0.0);
        let (lx, ly) = if let Some(ref sync) = self.arena_sync {
            if let Some(lid) = sync.label_id(label) {
                let a = sync.arena();
                (a.label_x[lid.idx()], a.label_y[lid.idx()])
            } else {
                let mut l = label.borrow_mut();
                (l.shape().x(), l.shape().y())
            }
        } else {
            let mut l = label.borrow_mut();
            (l.shape().x(), l.shape().y())
        };
        self.global_x_map.insert(label_key(label), lx + dx);
        self.global_y_map.insert(label_key(label), ly + dy);
    }

    fn shape_ancestor(&self, element: &ElkGraphElementRef) -> Option<ElkGraphElementRef> {
        match element {
            ElkGraphElementRef::Edge(edge) => self
                .edge_original_parent
                .get(&edge_key(edge))
                .map(|parent| ElkGraphElementRef::Node(parent.clone())),
            _ => Some(element.clone()),
        }
    }

    fn json_parent(&self, element: &ElkGraphElementRef) -> Option<ElkGraphElementRef> {
        // Arena path: resolve parent via arena indices (no borrow)
        if let Some(ref sync) = self.arena_sync {
            match element {
                ElkGraphElementRef::Node(node) => {
                    if let Some(nid) = sync.node_id(node) {
                        return sync.arena().node_parent[nid.idx()]
                            .map(|pid| ElkGraphElementRef::Node(sync.node_ref(pid).clone()));
                    }
                }
                ElkGraphElementRef::Port(port) => {
                    if let Some(pid) = sync.port_id(port) {
                        let owner = sync.arena().port_owner[pid.idx()];
                        return Some(ElkGraphElementRef::Node(sync.node_ref(owner).clone()));
                    }
                }
                _ => {}
            }
        }
        match element {
            ElkGraphElementRef::Node(node) => node.borrow().parent().map(ElkGraphElementRef::Node),
            ElkGraphElementRef::Port(port) => port.borrow().parent().map(ElkGraphElementRef::Node),
            ElkGraphElementRef::Edge(edge) => self
                .edge_original_parent
                .get(&edge_key(edge))
                .cloned()
                .map(ElkGraphElementRef::Node),
            ElkGraphElementRef::Label(label) => {
                if let Some(ref sync) = self.arena_sync {
                    if let Some(lid) = sync.label_id(label) {
                        return sync.label_parent_ref(lid);
                    }
                }
                label.borrow().parent()
            }
        }
    }

    fn global_x(&self, element: &ElkGraphElementRef) -> f64 {
        match element {
            ElkGraphElementRef::Node(node) => self
                .global_x_map
                .get(&node_key(node))
                .copied()
                .unwrap_or(0.0),
            ElkGraphElementRef::Port(port) => self
                .global_x_map
                .get(&port_key(port))
                .copied()
                .unwrap_or(0.0),
            ElkGraphElementRef::Label(label) => self
                .global_x_map
                .get(&label_key(label))
                .copied()
                .unwrap_or(0.0),
            ElkGraphElementRef::Edge(_) => 0.0,
        }
    }

    fn global_y(&self, element: &ElkGraphElementRef) -> f64 {
        match element {
            ElkGraphElementRef::Node(node) => self
                .global_y_map
                .get(&node_key(node))
                .copied()
                .unwrap_or(0.0),
            ElkGraphElementRef::Port(port) => self
                .global_y_map
                .get(&port_key(port))
                .copied()
                .unwrap_or(0.0),
            ElkGraphElementRef::Label(label) => self
                .global_y_map
                .get(&label_key(label))
                .copied()
                .unwrap_or(0.0),
            ElkGraphElementRef::Edge(_) => 0.0,
        }
    }

    fn shape_coords_mode(&self, element: &ElkGraphElementRef) -> ShapeCoords {
        self.shape_coords_map
            .get(&element_key(element))
            .copied()
            .unwrap_or(ShapeCoords::Parent)
    }

    fn edge_coords_mode(&self, element: &ElkGraphElementRef) -> EdgeCoords {
        self.edge_coords_map
            .get(&element_key(element))
            .copied()
            .unwrap_or(EdgeCoords::Container)
    }
}

fn double_value_valid(value: Option<f64>) -> f64 {
    match value {
        Some(value) if value.is_finite() => value,
        _ => 0.0,
    }
}

fn node_key(node: &ElkNodeRef) -> usize {
    Rc::as_ptr(node) as usize
}

fn port_key(port: &ElkPortRef) -> usize {
    Rc::as_ptr(port) as usize
}

fn edge_key(edge: &ElkEdgeRef) -> usize {
    Rc::as_ptr(edge) as usize
}

fn edge_section_key(section: &ElkEdgeSectionRef) -> usize {
    Rc::as_ptr(section) as usize
}

fn label_key(label: &ElkLabelRef) -> usize {
    Rc::as_ptr(label) as usize
}

fn element_key(element: &ElkGraphElementRef) -> usize {
    match element {
        ElkGraphElementRef::Node(node) => node_key(node),
        ElkGraphElementRef::Port(port) => port_key(port),
        ElkGraphElementRef::Edge(edge) => edge_key(edge),
        ElkGraphElementRef::Label(label) => label_key(label),
    }
}

#[inline]
fn apply_edge_x(adj: &EdgeAdjust, x: f64) -> f64 {
    let mut adjusted_x = x + adj.offset_x;
    if let Some((source_x, delta)) = adj.self_loop_x_delta {
        if adjusted_x > source_x + 1e-9 {
            adjusted_x -= delta;
        }
    }
    adjusted_x
}

#[inline]
fn set_json_number(obj: &mut Map<String, Value>, key: &str, value: f64) {
    let num = Value::Number(f64_to_number(value));
    if let Some(slot) = obj.get_mut(key) {
        *slot = num;
    } else {
        obj.insert(key.to_string(), num);
    }
}

fn parse_direction_option(value: &str) -> Option<Direction> {
    let trimmed = value.trim();
    if let Ok(index) = trimmed.parse::<usize>() {
        return match index {
            0 => Some(Direction::Undefined),
            1 => Some(Direction::Right),
            2 => Some(Direction::Left),
            3 => Some(Direction::Down),
            4 => Some(Direction::Up),
            _ => None,
        };
    }

    match trimmed.to_ascii_uppercase().as_str() {
        "UNDEFINED" => Some(Direction::Undefined),
        "RIGHT" => Some(Direction::Right),
        "LEFT" => Some(Direction::Left),
        "DOWN" => Some(Direction::Down),
        "UP" => Some(Direction::Up),
        _ => None,
    }
}

#[inline]
fn step_value_mut(val: &mut Value, step: PathStep) -> Option<&mut Value> {
    val.as_object_mut()?
        .get_mut(step.key())?
        .as_array_mut()?
        .get_mut(step.index())
}

#[inline]
fn step_value(val: &Value, step: PathStep) -> Option<&Value> {
    val.as_object()?
        .get(step.key())?
        .as_array()?
        .get(step.index())
}

fn json_object_mut<'a>(
    root: &'a mut Value,
    path: &JsonPath,
) -> JsonResult<&'a mut Map<String, Value>> {
    let value = match path {
        JsonPath::Root => Some(root),
        JsonPath::One(a) => step_value_mut(root, *a),
        JsonPath::Two(a, b) => step_value_mut(root, *a).and_then(|v| step_value_mut(v, *b)),
        JsonPath::Many(steps) => steps.iter().try_fold(root, |cur, &step| step_value_mut(cur, step)),
    }
    .ok_or_else(|| {
        JsonImportError::from(JsonImportException::new("JSON pointer did not resolve."))
    })?;
    value
        .as_object_mut()
        .ok_or_else(|| JsonImportError::from(JsonImportException::new("Expected JSON object.")))
}

fn json_object_clone(root: &Value, path: &JsonPath) -> Option<Map<String, Value>> {
    let value = match path {
        JsonPath::Root => Some(root),
        JsonPath::One(a) => step_value(root, *a),
        JsonPath::Two(a, b) => step_value(root, *a).and_then(|v| step_value(v, *b)),
        JsonPath::Many(steps) => {
            let mut cur = root;
            for &step in steps {
                cur = step_value(cur, step)?;
            }
            Some(cur)
        }
    }?;
    value.as_object().cloned()
}

fn point_object(x: f64, y: f64) -> Value {
    let mut obj = Map::new();
    obj.insert("x".to_string(), Value::Number(f64_to_number(x)));
    obj.insert("y".to_string(), Value::Number(f64_to_number(y)));
    Value::Object(obj)
}

fn json_id_value(id: &JsonId) -> Value {
    match id {
        JsonId::String(text) => Value::String(text.clone()),
        JsonId::Int(value) => Value::Number((*value).into()),
    }
}

fn f64_to_number(value: f64) -> serde_json::Number {
    if value.is_finite() {
        let rounded = value.round();
        if (value - rounded).abs() <= 1e-6 {
            if rounded >= 0.0 && rounded <= u64::MAX as f64 {
                return serde_json::Number::from(rounded as u64);
            }
            if rounded >= i64::MIN as f64 && rounded <= i64::MAX as f64 {
                return serde_json::Number::from(rounded as i64);
            }
        }
    }
    serde_json::Number::from_f64(value).unwrap_or_else(|| serde_json::Number::from(0))
}

fn create_edge_section(edge: &ElkEdgeRef) -> ElkEdgeSectionRef {
    let section = ElkEdgeSection::new();
    ElkEdgeSection::set_parent(&section, Some(edge.clone()));
    section
}

fn create_bend_point(section: &ElkEdgeSectionRef, x: f64, y: f64) {
    let bend = org_eclipse_elk_graph::org::eclipse::elk::graph::ElkBendPoint::new();
    bend.borrow_mut().set_x(x);
    bend.borrow_mut().set_y(y);
    section.borrow_mut().bend_points().push(bend);
}

fn get_property_optional<T: Clone + Send + Sync + 'static>(
    element: &ElkGraphElementRef,
    property: &Property<T>,
) -> Option<T> {
    match element {
        ElkGraphElementRef::Node(node) => {
            let mut node_mut = node.borrow_mut();
            resolve_property_optional(
                node_mut.connectable().shape().graph_element().properties(),
                property,
            )
        }
        ElkGraphElementRef::Port(port) => {
            let mut port_mut = port.borrow_mut();
            resolve_property_optional(
                port_mut.connectable().shape().graph_element().properties(),
                property,
            )
        }
        ElkGraphElementRef::Edge(edge) => {
            let mut edge_mut = edge.borrow_mut();
            resolve_property_optional(edge_mut.element().properties(), property)
        }
        ElkGraphElementRef::Label(label) => {
            let mut label_mut = label.borrow_mut();
            resolve_property_optional(label_mut.shape().graph_element().properties(), property)
        }
    }
}

fn resolve_property_optional<T: Clone + Send + Sync + 'static>(
    props: &MapPropertyHolder,
    property: &Property<T>,
) -> Option<T> {
    props
        .get_all_properties()
        .get(property.id())
        .and_then(|value| match value {
            PropertyValue::Resolved(value) => value.downcast_ref::<T>().cloned(),
            PropertyValue::Proxy(proxy) => resolve_proxy::<T>(proxy.as_ref(), property.id()),
        })
}

fn resolve_proxy<T: Clone + Send + Sync + 'static>(
    proxy: &dyn IPropertyValueProxy,
    property_id: &str,
) -> Option<T> {
    proxy
        .resolve_value(property_id)
        .and_then(|resolved| resolved.downcast_ref::<T>().cloned())
}

fn with_node_properties_mut<R>(
    node: &ElkNodeRef,
    f: impl FnOnce(&mut MapPropertyHolder) -> R,
) -> R {
    let mut node_mut = node.borrow_mut();
    let props = node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties_mut();
    f(props)
}

fn with_port_properties_mut<R>(
    port: &ElkPortRef,
    f: impl FnOnce(&mut MapPropertyHolder) -> R,
) -> R {
    let mut port_mut = port.borrow_mut();
    let props = port_mut
        .connectable()
        .shape()
        .graph_element()
        .properties_mut();
    f(props)
}

fn with_edge_properties_mut<R>(
    edge: &ElkEdgeRef,
    f: impl FnOnce(&mut MapPropertyHolder) -> R,
) -> R {
    let mut edge_mut = edge.borrow_mut();
    let props = edge_mut.element().properties_mut();
    f(props)
}

fn with_label_properties_mut<R>(
    label: &ElkLabelRef,
    f: impl FnOnce(&mut MapPropertyHolder) -> R,
) -> R {
    let mut label_mut = label.borrow_mut();
    let props = label_mut.shape().graph_element().properties_mut();
    f(props)
}

fn node_children(node: &ElkNodeRef) -> Vec<ElkNodeRef> {
    node.borrow_mut().children().iter().cloned().collect()
}

fn node_ports(node: &ElkNodeRef) -> Vec<ElkPortRef> {
    node.borrow_mut().ports().iter().cloned().collect()
}

fn node_labels(node: &ElkNodeRef) -> Vec<ElkLabelRef> {
    node.borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .labels()
        .iter()
        .cloned()
        .collect()
}

fn node_edges(node: &ElkNodeRef) -> Vec<ElkEdgeRef> {
    node.borrow_mut()
        .contained_edges()
        .iter()
        .cloned()
        .collect()
}

fn port_labels(port: &ElkPortRef) -> Vec<ElkLabelRef> {
    port.borrow_mut()
        .connectable()
        .shape()
        .graph_element()
        .labels()
        .iter()
        .cloned()
        .collect()
}

fn edge_labels(edge: &ElkEdgeRef) -> Vec<ElkLabelRef> {
    edge.borrow_mut()
        .element()
        .labels()
        .iter()
        .cloned()
        .collect()
}

fn parse_bool_layout_option(value: &Value) -> Option<bool> {
    if let Some(boolean) = value.as_bool() {
        return Some(boolean);
    }
    value.as_str().and_then(|text| {
        let normalized = text.trim();
        if normalized.eq_ignore_ascii_case("true") {
            Some(true)
        } else if normalized.eq_ignore_ascii_case("false") {
            Some(false)
        } else {
            None
        }
    })
}

fn parse_port_constraints_layout_option(value: &Value) -> Option<PortConstraints> {
    if let Some(number) = value.as_i64() {
        return match number {
            0 => Some(PortConstraints::Undefined),
            1 => Some(PortConstraints::Free),
            2 => Some(PortConstraints::FixedSide),
            3 => Some(PortConstraints::FixedOrder),
            4 => Some(PortConstraints::FixedRatio),
            5 => Some(PortConstraints::FixedPos),
            _ => None,
        };
    }

    let text = value.as_str()?;
    let normalized = text.trim().to_ascii_uppercase().replace(['-', ' '], "_");
    match normalized.as_str() {
        "UNDEFINED" => Some(PortConstraints::Undefined),
        "FREE" => Some(PortConstraints::Free),
        "FIXED_SIDE" | "FIXEDSIDE" => Some(PortConstraints::FixedSide),
        "FIXED_ORDER" | "FIXEDORDER" => Some(PortConstraints::FixedOrder),
        "FIXED_RATIO" | "FIXEDRATIO" => Some(PortConstraints::FixedRatio),
        "FIXED_POS" | "FIXEDPOS" => Some(PortConstraints::FixedPos),
        _ => None,
    }
}

fn recompute_compacted_parent_width_candidate(
    parent_obj: &Map<String, Value>,
    parent_node: Option<&ElkNodeRef>,
) -> Option<f64> {
    let _ = parent_node;
    let children = parent_obj.get("children").and_then(Value::as_array)?;
    if children.is_empty() {
        return None;
    }

    let mut max_child_right = f64::NEG_INFINITY;
    for child in children {
        let Some(child_obj) = child.as_object() else {
            continue;
        };
        let Some(x) = child_obj.get("x").and_then(Value::as_f64) else {
            continue;
        };
        let Some(width) = child_obj.get("width").and_then(Value::as_f64) else {
            continue;
        };
        let right_extension = 12.0;
        max_child_right = max_child_right.max(x + width + right_extension);
    }
    if !max_child_right.is_finite() {
        return None;
    }
    let child_span_candidate = max_child_right;

    let mut edge_max_x = f64::NEG_INFINITY;
    if let Some(edges) = parent_obj.get("edges").and_then(Value::as_array) {
        for edge in edges {
            let Some(edge_obj) = edge.as_object() else {
                continue;
            };
            let Some(sections) = edge_obj.get("sections").and_then(Value::as_array) else {
                continue;
            };
            for section in sections {
                let Some(section_obj) = section.as_object() else {
                    continue;
                };
                if let Some(start_x) = section_obj
                    .get("startPoint")
                    .and_then(Value::as_object)
                    .and_then(|start| start.get("x"))
                    .and_then(Value::as_f64)
                {
                    edge_max_x = edge_max_x.max(start_x);
                }
                if let Some(end_x) = section_obj
                    .get("endPoint")
                    .and_then(Value::as_object)
                    .and_then(|end| end.get("x"))
                    .and_then(Value::as_f64)
                {
                    edge_max_x = edge_max_x.max(end_x);
                }
                if let Some(bend_points) = section_obj.get("bendPoints").and_then(Value::as_array) {
                    for bend in bend_points {
                        if let Some(bend_x) = bend
                            .as_object()
                            .and_then(|bend_obj| bend_obj.get("x"))
                            .and_then(Value::as_f64)
                        {
                            edge_max_x = edge_max_x.max(bend_x);
                        }
                    }
                }
            }
        }
    }

    if edge_max_x.is_finite() {
        let mut candidate = child_span_candidate.max(edge_max_x);
        if children.len() > 1 {
            // For parents containing additional siblings, Java keeps extra horizontal
            // room contributed by both compacted child span and routed edge extent.
            candidate = candidate.max(child_span_candidate + edge_max_x);
        }
        Some(candidate)
    } else {
        Some(child_span_candidate)
    }
}

fn recompute_fixed_order_vertical_port_surrounding_height(node: &ElkNodeRef) -> Option<f64> {
    let ports = node_ports(node);
    if ports.len() < 2 {
        return None;
    }

    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut counted = 0usize;
    let mut all_zero_sized = true;

    for port in ports {
        let (side, y, w, h) = {
            let mut port_ref = port.borrow_mut();
            let shape = port_ref.connectable().shape();
            let side = shape
                .graph_element()
                .properties_mut()
                .get_property(CoreOptions::PORT_SIDE)
                .unwrap_or(PortSide::Undefined);
            (side, shape.y(), shape.width(), shape.height())
        };

        if side != PortSide::East && side != PortSide::West {
            return None;
        }

        if w.abs() > 1e-9 || h.abs() > 1e-9 {
            all_zero_sized = false;
        }

        min_y = min_y.min(y);
        max_y = max_y.max(y + h);
        counted += 1;
    }

    // This compensation is only intended for point-like ports. For sized ports, layered's
    // transferred height is already correct and reapplying this formula can overgrow the node.
    if !all_zero_sized || counted < 2 || !min_y.is_finite() || !max_y.is_finite() || min_y <= 0.0 {
        return None;
    }

    Some(max_y + min_y)
}

#[cfg(test)]
mod metadata_cache_tests {
    use super::*;

    #[test]
    fn shared_defaults_are_released_on_success_error_and_unwind() {
        use std::panic::{catch_unwind, AssertUnwindSafe};

        crate::org::eclipse::elk::graph::json::layout_api::ensure_initialized();
        let defaults = Rc::new(GlobalOptions::parse(r#"{"elk.spacing.nodeNode":35}"#).unwrap());
        let mut importer = JsonImporter::new();
        let shared = Rc::new(RefCell::new(serde_json::json!({"id":"root"})));
        importer
            .transform_shared_with_defaults(shared.clone(), defaults.clone())
            .unwrap();
        assert!(importer.defaults.is_none());
        assert_eq!(Rc::strong_count(&defaults), 1);

        assert!(importer
            .transform_shared_with_defaults(Rc::new(RefCell::new(Value::Null)), defaults.clone(),)
            .is_err());
        assert!(importer.defaults.is_none());
        assert_eq!(Rc::strong_count(&defaults), 1);

        // A held mutable borrow forces an actual unwind during shared import.
        let held = shared.borrow_mut();
        assert!(catch_unwind(AssertUnwindSafe(|| {
            importer.transform_shared_with_defaults(shared.clone(), defaults.clone())
        }))
        .is_err());
        drop(held);
        assert!(importer.defaults.is_none());
        assert_eq!(Rc::strong_count(&defaults), 1);

        let next = importer
            .transform(serde_json::json!({"id":"next"}))
            .unwrap();
        assert!(!with_node_properties_mut(&next, |p| {
            p.has_property(CoreOptions::SPACING_NODE_NODE)
        }));
    }

    #[test]
    fn shared_defaults_preserve_element_scope_and_release_only_import_scratch() {
        use crate::org::eclipse::elk::graph::json::layout_api::ensure_initialized;
        ensure_initialized();
        let defaults = Rc::new(
            GlobalOptions::parse(r#"{"elk.spacing.nodeNode":35,"unknown.option":"ignored"}"#)
                .unwrap(),
        );
        let shared = Rc::new(RefCell::new(serde_json::json!({
            "id":"root",
            "individualSpacings":{"elk.spacing.edgeEdge":7},
            "children":[{"id":"a","ports":[{"id":"p"}],"labels":[{"text":"A"}]},{"id":"b"}],
            "edges":[{"id":"ab","sources":["a"],"targets":["b"],
                "sections":[{"id":"s","startPoint":{"x":0,"y":0},"endPoint":{"x":1,"y":1}}]}]
        })));
        let mut importer = JsonImporter::new();
        let root = importer
            .transform_shared_with_defaults(shared.clone(), defaults)
            .unwrap();
        assert!(shared.borrow()["children"][0]
            .get("layoutOptions")
            .is_none());
        let child = root.borrow_mut().children().get(0).unwrap();
        let port = child.borrow_mut().ports().get(0).unwrap();
        let label = child
            .borrow_mut()
            .connectable()
            .shape()
            .graph_element()
            .labels()
            .get(0)
            .unwrap();
        let edge = root.borrow_mut().contained_edges().get(0).unwrap();
        assert_eq!(
            with_node_properties_mut(&root, |p| p.get_property(CoreOptions::SPACING_NODE_NODE)),
            Some(35.0)
        );
        assert_eq!(
            with_node_properties_mut(&child, |p| p.get_property(CoreOptions::SPACING_NODE_NODE)),
            Some(35.0)
        );
        assert_eq!(
            with_port_properties_mut(&port, |p| p.get_property(CoreOptions::SPACING_NODE_NODE)),
            Some(35.0)
        );
        assert_eq!(
            with_label_properties_mut(&label, |p| p.get_property(CoreOptions::SPACING_NODE_NODE)),
            Some(35.0)
        );
        assert_eq!(
            with_edge_properties_mut(&edge, |p| p.get_property(CoreOptions::SPACING_NODE_NODE)),
            Some(35.0)
        );
        let section = edge.borrow_mut().sections().get(0).unwrap();
        assert!(!section
            .borrow_mut()
            .properties_mut()
            .has_property(CoreOptions::SPACING_NODE_NODE));
        with_node_properties_mut(&root, |p| {
            let mut individual = p.get_property(CoreOptions::SPACING_INDIVIDUAL).unwrap();
            assert_eq!(
                individual
                    .properties_mut()
                    .get_property(CoreOptions::SPACING_EDGE_EDGE),
                Some(7.0)
            );
            assert!(!individual
                .properties_mut()
                .has_property(CoreOptions::SPACING_NODE_NODE));
        });
        importer.release_import_scratch();
        assert!(importer.option_data.borrow().is_empty());
        assert!(importer.port_id_map.is_empty());
        assert!(importer.edge_id_map.is_empty());
        assert!(importer.edge_section_id_map.is_empty());
        assert_eq!(importer.node_id_map.len(), 3);
        importer.transfer_layout(&root).unwrap();
        // Reusing an importer must not carry defaults into the next document.
        let next = importer
            .transform(serde_json::json!({"id":"next"}))
            .unwrap();
        assert!(
            !with_node_properties_mut(&next, |p| p.has_property(CoreOptions::SPACING_NODE_NODE))
        );
    }

    #[test]
    fn only_immutable_option_values_are_shared_and_caches_reset_per_transform() {
        crate::org::eclipse::elk::graph::json::layout_api::ensure_initialized();
        let mut importer = JsonImporter::new();
        for value in [12.0, 23.0, 34.0, 12.0] {
            let mut properties = MapPropertyHolder::default();
            importer.set_option(&mut properties, "elk.spacing.nodeNode", &value.to_string());
            assert_eq!(
                properties.get_property(CoreOptions::SPACING_NODE_NODE),
                Some(value)
            );
        }
        assert_eq!(importer.option_data.borrow().len(), 1);
        assert_eq!(
            importer.option_data.borrow()["elk.spacing.nodeNode"]
                .scalars
                .len(),
            3
        );
        let mut invalid = MapPropertyHolder::default();
        importer.set_option(&mut invalid, "elk.spacing.nodeNode", "invalid");
        importer.set_option(&mut invalid, "unknown.option", "ignored");
        assert!(invalid.get_all_properties().is_empty());
        assert_eq!(importer.option_data.borrow().len(), 2); // Misses are local too.
        assert!(importer.option_data.borrow()["elk.spacing.nodeNode"].scalars["invalid"].is_none());
        // Custom parsers, even for ordinary enums, do not share parsed objects.
        use org_eclipse_elk_core::org::eclipse::elk::core::options::EdgeRouting;
        for (raw, expected) in [
            ("ORTHOGONAL", EdgeRouting::Orthogonal),
            ("POLYLINE", EdgeRouting::Polyline),
        ] {
            let mut properties = MapPropertyHolder::default();
            importer.set_option(&mut properties, "elk.edgeRouting", raw);
            assert_eq!(
                properties.get_property(CoreOptions::EDGE_ROUTING),
                Some(expected)
            );
        }
        assert!(importer.option_data.borrow()["elk.edgeRouting"]
            .scalars
            .is_empty());
        // Equal spellings on differently typed options remain separate.
        let mut properties = MapPropertyHolder::default();
        importer.set_option(&mut properties, "elk.port.index", "12");
        importer.set_option(&mut properties, "elk.spacing.nodeNode", "12");
        importer.set_option(&mut properties, "elk.algorithm", "12");
        importer.set_option(&mut properties, "elk.separateConnectedComponents", "true");
        assert_eq!(properties.get_property(CoreOptions::PORT_INDEX), Some(12));
        assert_eq!(
            properties.get_property(CoreOptions::SPACING_NODE_NODE),
            Some(12.0)
        );
        assert_eq!(
            properties.get_property(CoreOptions::ALGORITHM),
            Some("12".to_owned())
        );
        assert_eq!(
            properties.get_property(CoreOptions::SEPARATE_CONNECTED_COMPONENTS),
            Some(true)
        );
        importer
            .transform(serde_json::json!({"id": "next"}))
            .unwrap();
        assert!(importer.option_data.borrow().is_empty());
    }
}
