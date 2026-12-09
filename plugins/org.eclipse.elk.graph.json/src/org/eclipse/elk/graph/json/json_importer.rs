use std::any::Any;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;

use serde_json::{Map, Value};

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::InternalProperties;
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
    ElkGraphElementRef, ElkLabelRef, ElkNodeRef, ElkPortRef,
};

use super::json_adapter::{JsonAdapter, JsonId};
use super::json_import_exception::{JsonImportError, JsonImportException};
use super::layout_api::GlobalOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_parse::{
    java_enum_ordinal, java_enum_set_ordinals, java_equals_ignore_case_ascii,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

type JsonResult<T> = Result<T, JsonImportError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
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

/// The values of the options that the adjustments of the JSON output after the layout read.
#[derive(Default)]
struct NodeOptionValues<'v> {
    hierarchy_handling: Option<&'v Value>,
    inside_self_loops_activate: Option<&'v Value>,
    node_size_constraints: Option<&'v Value>,
    port_constraints: Option<&'v Value>,
}

struct CachedOption {
    metadata: Option<LayoutOptionData>,
    // Only parse_value's immutable built-in scalar types share values. Object,
    // enum and enum-set parsers continue to run separately for every element.
    scalars: FxHashMap<String, Option<Arc<dyn Any + Send + Sync>>>,
}

/// Split string/int ID map so lookups from `Value::String` never clone strings.
struct IdMap<V> {
    strings: FxHashMap<String, V>,
    ints: FxHashMap<i64, V>,
}

impl<V> Default for IdMap<V> {
    fn default() -> Self {
        Self {
            strings: FxHashMap::default(),
            ints: FxHashMap::default(),
        }
    }
}

impl<V> IdMap<V> {
    #[inline]
    fn insert(&mut self, id: JsonId, value: V) {
        match id {
            JsonId::String(s) => {
                self.strings.insert(s, value);
            }
            JsonId::Int(i) => {
                self.ints.insert(i, value);
            }
        }
    }

    #[inline]
    fn get(&self, id: &JsonId) -> Option<&V> {
        match id {
            JsonId::String(s) => self.strings.get(s.as_str()),
            JsonId::Int(i) => self.ints.get(i),
        }
    }

    #[inline]
    fn get_str(&self, s: &str) -> Option<&V> {
        self.strings.get(s)
    }

    #[inline]
    fn get_value(&self, value: &Value) -> JsonResult<Option<&V>> {
        if let Value::String(s) = value {
            return Ok(self.strings.get(s.as_str()));
        }
        let id = JsonAdapter::as_id(value)?;
        Ok(self.get(&id))
    }

    #[inline]
    fn clear(&mut self) {
        self.strings.clear();
        self.ints.clear();
    }

    #[inline]
    fn reserve_strings(&mut self, additional: usize) {
        self.strings.reserve(additional);
    }

    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.strings.is_empty() && self.ints.is_empty()
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.strings.len() + self.ints.len()
    }

    fn values(&self) -> impl Iterator<Item = &V> {
        self.strings.values().chain(self.ints.values())
    }
}

#[derive(Default)]
pub struct JsonImporter {
    // Cleared before every transform; entries never depend on a document.
    option_data: RefCell<FxHashMap<String, CachedOption>>,
    defaults: Option<Rc<GlobalOptions>>,
    node_id_map: IdMap<ElkNodeRef>,
    port_id_map: IdMap<ElkPortRef>,
    edge_id_map: IdMap<ElkEdgeRef>,
    edge_section_id_map: IdMap<ElkEdgeSectionRef>,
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
    /// The edges that no node contains: both ends are the root node or ports of it. A
    /// shape refers to its edges weakly, so nothing else keeps such an edge. In Java the
    /// ports still list it, and the layout algorithm counts it for their sides.
    uncontained_edges: Vec<ElkEdgeRef>,
    global_x_map: RefCell<FxHashMap<usize, f64>>,
    global_y_map: RefCell<FxHashMap<usize, f64>>,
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
        self.port_id_map = IdMap::default();
        self.edge_id_map = IdMap::default();
        self.edge_section_id_map = IdMap::default();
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
                .is_some_and(|root_obj| self.has_include_children_option(root_obj))
        };
        self.global_x_map.borrow_mut().clear();
        self.global_y_map.borrow_mut().clear();
        self.shape_coords_map.clear();
        self.edge_coords_map.clear();

        let mut root = model.borrow_mut();

        self.transfer_nodes_and_ports(graph, &mut root)?;
        self.transfer_edges_and_labels(graph, &mut root)?;
        self.fix_parent_widths_for_compacted_passthrough_nodes(&mut root)?;
        self.fix_parent_heights_for_compacted_vertical_nodes(&mut root)?;

        Ok(())
    }

    /// Fast zero-allocation JSON output path for `layout_api::layout_json`.
    ///
    /// Streams layout coordinates, edge sections, bend points, and junction points
    /// directly into a pre-sized UTF-8 buffer without inserting thousands of
    /// temporary `serde_json::Map` / `Value` nodes into the input JSON tree.
    ///
    /// Returns `Ok(None)` when rare coordinate-mode overrides, pre-existing edge
    /// sections, or self-loop/passthrough post-compaction apply, letting the caller
    /// fall back seamlessly to `transfer_layout` + `serde_json::to_writer`.
    pub(crate) fn try_transfer_and_serialize_into(
        &mut self,
        graph: &ElkNodeRef,
        input_json_len: usize,
        out: &mut Vec<u8>,
    ) -> JsonResult<bool> {
        if !serde_json_map_is_sorted()
            || !self.edge_section_ptr_map.is_empty()
            || ElkTrace::global().json_edge_adjust
        {
            return Ok(false);
        }
        let model = self
            .input_model
            .clone()
            .ok_or_else(|| JsonImportException::new("No input model available."))?;
        let json_root = model.borrow();
        let Some(root_obj) = json_root.as_object() else {
            return Ok(false);
        };
        let include_children_hint = self.has_include_children_option(root_obj);

        let Some(index) = self.collect_stream_index(graph, &json_root, include_children_hint)?
        else {
            return Ok(false);
        };

        let est_cap = input_json_len
            .saturating_mul(2)
            .saturating_add(self.edge_ptr_map.len().saturating_mul(280))
            .max(256);
        out.clear();
        if out.capacity() < est_cap {
            out.reserve(est_cap);
        }
        self.write_node_object(graph, root_obj, &JsonPath::Root, &index, out);
        Ok(true)
    }

    fn collect_stream_index(
        &self,
        root: &ElkNodeRef,
        json_root: &Value,
        include_children_hint: bool,
    ) -> JsonResult<Option<StreamIndex>> {
        let root_obj = json_root
            .as_object()
            .ok_or_else(|| JsonImportException::new("Expected JSON object."))?;
        let root_children_json = root_obj.get("children").and_then(Value::as_array);
        let root_edges_json = root_obj.get("edges").and_then(Value::as_array);

        let mut index = StreamIndex {
            root_children: vec![None; root_children_json.map_or(0, Vec::len)],
            root_edges: vec![None; root_edges_json.map_or(0, Vec::len)],
            nodes: FxHashMap::default(),
            ports: FxHashMap::default(),
            edges: FxHashMap::default(),
            labels: FxHashMap::default(),
        };

        let mut stack = vec![root.clone()];
        while let Some(node) = stack.pop() {
            let nkey = node_key(&node);
            let path = self
                .node_ptr_map
                .get(&nkey)
                .ok_or_else(|| JsonImportException::new("Node did not exist in input."))?;

            let json_obj = match path {
                JsonPath::Root => root_obj,
                JsonPath::One(PathStep::Children(i)) => root_children_json
                    .and_then(|arr| arr.get(*i))
                    .and_then(Value::as_object)
                    .ok_or_else(|| JsonImportException::new("JSON pointer did not resolve."))?,
                _ => json_object_ref(json_root, path)?,
            };

            let (node_width, node_height, has_coord_override, labels, ports, edges, children) = {
                let mut n = node.borrow_mut();
                let shape = n.connectable().shape();
                let w = shape.width();
                let h = shape.height();
                let props = shape.graph_element().properties();
                let coord_override = !props.is_empty()
                    && (resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS).is_some()
                        || resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS)
                            .is_some());
                let labels = {
                    let list = shape.graph_element().labels();
                    if list.is_empty() {
                        Vec::new()
                    } else {
                        list.iter().cloned().collect()
                    }
                };
                let ports = if n.ports().is_empty() {
                    Vec::new()
                } else {
                    n.ports().iter().cloned().collect()
                };
                let edges = if n.contained_edges().is_empty() {
                    Vec::new()
                } else {
                    n.contained_edges().iter().cloned().collect()
                };
                let children = if n.children().is_empty() {
                    Vec::new()
                } else {
                    n.children().iter().cloned().collect()
                };
                (w, h, coord_override, labels, ports, edges, children)
            };

            if has_coord_override {
                return Ok(None);
            }

            let options = self.node_option_values(json_obj);
            let inside_self_loops_active = options
                .inside_self_loops_activate
                .and_then(parse_bool_layout_option)
                .unwrap_or(false);
            let maybe_passthrough = !inside_self_loops_active
                && !include_children_hint
                && (node_height - 24.0).abs() <= 1e-9
                && ((node_width - 24.0).abs() <= 1e-9 || (node_width - 64.0).abs() <= 1e-9);
            let needs_fixed_order_check = options
                .node_size_constraints
                .and_then(Value::as_str)
                .is_some_and(size_constraints_have_ports_and_port_labels);
            if inside_self_loops_active || maybe_passthrough || needs_fixed_order_check {
                return Ok(None);
            }

            match path {
                JsonPath::Root => {}
                JsonPath::One(PathStep::Children(i)) if *i < index.root_children.len() => {
                    index.root_children[*i] = Some(node.clone());
                }
                _ => {
                    index.nodes.insert(path.clone(), node.clone());
                }
            }

            for label in labels {
                let lkey = label_key(&label);
                let lpath = self
                    .label_ptr_map
                    .get(&lkey)
                    .ok_or_else(|| JsonImportException::new("Label did not exist in input."))?;
                let _ = json_object_ref(json_root, lpath)?;
                let coord_override = {
                    let mut l = label.borrow_mut();
                    let props = l.shape().graph_element().properties();
                    !props.is_empty()
                        && (resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS)
                            .is_some()
                            || resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS)
                                .is_some())
                };
                if coord_override {
                    return Ok(None);
                }
                index.labels.insert(lpath.clone(), label);
            }

            for port in ports {
                let pkey = port_key(&port);
                let ppath = self
                    .port_ptr_map
                    .get(&pkey)
                    .ok_or_else(|| JsonImportException::new("Port did not exist in input."))?;
                let _ = json_object_ref(json_root, ppath)?;
                let (coord_override, port_labels) = {
                    let mut p = port.borrow_mut();
                    let shape = p.connectable().shape();
                    let props = shape.graph_element().properties();
                    let ov = !props.is_empty()
                        && (resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS)
                            .is_some()
                            || resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS)
                                .is_some());
                    let list = shape.graph_element().labels();
                    let pl = if list.is_empty() {
                        Vec::new()
                    } else {
                        list.iter().cloned().collect()
                    };
                    (ov, pl)
                };
                if coord_override {
                    return Ok(None);
                }
                index.ports.insert(ppath.clone(), port);
                for label in port_labels {
                    let lkey = label_key(&label);
                    let lpath = self
                        .label_ptr_map
                        .get(&lkey)
                        .ok_or_else(|| JsonImportException::new("Label did not exist in input."))?;
                    let _ = json_object_ref(json_root, lpath)?;
                    let ov = {
                        let mut l = label.borrow_mut();
                        let props = l.shape().graph_element().properties();
                        !props.is_empty()
                            && (resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS)
                                .is_some()
                                || resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS)
                                    .is_some())
                    };
                    if ov {
                        return Ok(None);
                    }
                    index.labels.insert(lpath.clone(), label);
                }
            }

            for edge in edges {
                let ekey = edge_key(&edge);
                let epath = self
                    .edge_ptr_map
                    .get(&ekey)
                    .ok_or_else(|| JsonImportException::new("Edge did not exist in input."))?;
                match epath {
                    JsonPath::One(PathStep::Edges(i)) => {
                        root_edges_json
                            .and_then(|arr| arr.get(*i))
                            .and_then(Value::as_object)
                            .ok_or_else(|| {
                                JsonImportException::new("JSON pointer did not resolve.")
                            })?;
                    }
                    _ => {
                        let _ = json_object_ref(json_root, epath)?;
                    }
                }
                let (coord_override, needs_container_err, edge_labels) = {
                    let mut e = edge.borrow_mut();
                    let has_container = e.containing_node().is_some();
                    let has_sections = !e.sections().is_empty();
                    let props = e.element().properties();
                    let (ov, has_jps) = if props.is_empty() {
                        (false, false)
                    } else {
                        let ov = resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS)
                            .is_some()
                            || resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS)
                                .is_some()
                            || props
                                .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                                .unwrap_or(false);
                        let has_jps = props.has_property(CoreOptions::JUNCTION_POINTS)
                            && props
                                .get_property(CoreOptions::JUNCTION_POINTS)
                                .is_some_and(|jps| !jps.is_empty());
                        (ov, has_jps)
                    };
                    let list = e.element().labels();
                    let el = if list.is_empty() {
                        Vec::new()
                    } else {
                        list.iter().cloned().collect()
                    };
                    (ov, (has_sections || has_jps) && !has_container, el)
                };
                if coord_override {
                    return Ok(None);
                }
                if needs_container_err {
                    return Err(JsonImportError::from(JsonImportException::new(
                        "Edge has no container.",
                    )));
                }
                match epath {
                    JsonPath::One(PathStep::Edges(i)) if *i < index.root_edges.len() => {
                        index.root_edges[*i] = Some(edge);
                    }
                    _ => {
                        index.edges.insert(epath.clone(), edge);
                    }
                }
                for label in edge_labels {
                    let lkey = label_key(&label);
                    let lpath = self
                        .label_ptr_map
                        .get(&lkey)
                        .ok_or_else(|| JsonImportException::new("Label did not exist in input."))?;
                    let _ = json_object_ref(json_root, lpath)?;
                    let ov = {
                        let mut l = label.borrow_mut();
                        let props = l.shape().graph_element().properties();
                        !props.is_empty()
                            && (resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS)
                                .is_some()
                                || resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS)
                                    .is_some())
                    };
                    if ov {
                        return Ok(None);
                    }
                    index.labels.insert(lpath.clone(), label);
                }
            }

            stack.extend(children);
        }

        Ok(Some(index))
    }

    fn write_node_object(
        &self,
        node: &ElkNodeRef,
        json_obj: &Map<String, Value>,
        path: &JsonPath,
        index: &StreamIndex,
        out: &mut Vec<u8>,
    ) {
        let (x, y, w, h) = {
            let mut n = node.borrow_mut();
            let s = n.connectable().shape();
            (s.x(), s.y(), s.width(), s.height())
        };
        let injected: [(&str, f64); 4] = [("height", h), ("width", w), ("x", x), ("y", y)];
        let mut inj_idx = 0usize;
        let mut first = true;
        out.push(b'{');
        for (k, v) in json_obj {
            while inj_idx < 4 && injected[inj_idx].0 < k.as_str() {
                if !first {
                    out.push(b',');
                }
                first = false;
                write_json_str(out, injected[inj_idx].0);
                out.push(b':');
                write_json_f64(out, injected[inj_idx].1);
                inj_idx += 1;
            }
            if !first {
                out.push(b',');
            }
            first = false;
            if inj_idx < 4 && injected[inj_idx].0 == k.as_str() {
                write_json_str(out, injected[inj_idx].0);
                out.push(b':');
                write_json_f64(out, injected[inj_idx].1);
                inj_idx += 1;
                continue;
            }
            write_json_str(out, k);
            out.push(b':');
            match k.as_str() {
                "children" => {
                    if let Value::Array(arr) = v {
                        out.push(b'[');
                        let is_root = matches!(path, JsonPath::Root);
                        for (i, item) in arr.iter().enumerate() {
                            if i > 0 {
                                out.push(b',');
                            }
                            if let Some(child_obj) = item.as_object() {
                                let child_path = path.with_step(PathStep::Children(i));
                                let child_ref = if is_root {
                                    index.root_children.get(i).and_then(|o| o.as_ref())
                                } else {
                                    index.nodes.get(&child_path)
                                };
                                if let Some(child_node) = child_ref {
                                    ensure_sufficient_stack(|| {
                                        self.write_node_object(
                                            child_node,
                                            child_obj,
                                            &child_path,
                                            index,
                                            out,
                                        )
                                    });
                                } else {
                                    write_json_value(out, item);
                                }
                            } else {
                                write_json_value(out, item);
                            }
                        }
                        out.push(b']');
                    } else {
                        write_json_value(out, v);
                    }
                }
                "edges" => {
                    if let Value::Array(arr) = v {
                        out.push(b'[');
                        let is_root = matches!(path, JsonPath::Root);
                        for (i, item) in arr.iter().enumerate() {
                            if i > 0 {
                                out.push(b',');
                            }
                            if let Some(edge_obj) = item.as_object() {
                                if is_root {
                                    if let Some(edge_ref) =
                                        index.root_edges.get(i).and_then(|o| o.as_ref())
                                    {
                                        let edge_path = JsonPath::One(PathStep::Edges(i));
                                        self.write_edge_object(
                                            edge_ref,
                                            edge_obj,
                                            &edge_path,
                                            index,
                                            out,
                                        );
                                    } else {
                                        write_json_value(out, item);
                                    }
                                } else {
                                    let edge_path = path.with_step(PathStep::Edges(i));
                                    if let Some(edge_ref) = index.edges.get(&edge_path) {
                                        self.write_edge_object(
                                            edge_ref,
                                            edge_obj,
                                            &edge_path,
                                            index,
                                            out,
                                        );
                                    } else {
                                        write_json_value(out, item);
                                    }
                                }
                            } else {
                                write_json_value(out, item);
                            }
                        }
                        out.push(b']');
                    } else {
                        write_json_value(out, v);
                    }
                }
                "ports" => {
                    if let Value::Array(arr) = v {
                        out.push(b'[');
                        for (i, item) in arr.iter().enumerate() {
                            if i > 0 {
                                out.push(b',');
                            }
                            if let Some(port_obj) = item.as_object() {
                                let port_path = path.with_step(PathStep::Ports(i));
                                if let Some(port_ref) = index.ports.get(&port_path) {
                                    self.write_port_object(
                                        port_ref,
                                        port_obj,
                                        &port_path,
                                        index,
                                        out,
                                    );
                                } else {
                                    write_json_value(out, item);
                                }
                            } else {
                                write_json_value(out, item);
                            }
                        }
                        out.push(b']');
                    } else {
                        write_json_value(out, v);
                    }
                }
                "labels" => {
                    self.write_labels_array(v, path, index, out);
                }
                _ => write_json_value(out, v),
            }
        }
        while inj_idx < 4 {
            if !first {
                out.push(b',');
            }
            first = false;
            write_json_str(out, injected[inj_idx].0);
            out.push(b':');
            write_json_f64(out, injected[inj_idx].1);
            inj_idx += 1;
        }
        out.push(b'}');
    }

    fn write_port_object(
        &self,
        port: &ElkPortRef,
        json_obj: &Map<String, Value>,
        path: &JsonPath,
        index: &StreamIndex,
        out: &mut Vec<u8>,
    ) {
        let (x, y, w, h) = {
            let mut p = port.borrow_mut();
            let s = p.connectable().shape();
            (s.x(), s.y(), s.width(), s.height())
        };
        let injected: [(&str, f64); 4] = [("height", h), ("width", w), ("x", x), ("y", y)];
        let mut inj_idx = 0usize;
        let mut first = true;
        out.push(b'{');
        for (k, v) in json_obj {
            while inj_idx < 4 && injected[inj_idx].0 < k.as_str() {
                if !first {
                    out.push(b',');
                }
                first = false;
                write_json_str(out, injected[inj_idx].0);
                out.push(b':');
                write_json_f64(out, injected[inj_idx].1);
                inj_idx += 1;
            }
            if !first {
                out.push(b',');
            }
            first = false;
            if inj_idx < 4 && injected[inj_idx].0 == k.as_str() {
                write_json_str(out, injected[inj_idx].0);
                out.push(b':');
                write_json_f64(out, injected[inj_idx].1);
                inj_idx += 1;
                continue;
            }
            write_json_str(out, k);
            out.push(b':');
            if k.as_str() == "labels" {
                self.write_labels_array(v, path, index, out);
            } else {
                write_json_value(out, v);
            }
        }
        while inj_idx < 4 {
            if !first {
                out.push(b',');
            }
            first = false;
            write_json_str(out, injected[inj_idx].0);
            out.push(b':');
            write_json_f64(out, injected[inj_idx].1);
            inj_idx += 1;
        }
        out.push(b'}');
    }

    fn write_labels_array(
        &self,
        v: &Value,
        parent_path: &JsonPath,
        index: &StreamIndex,
        out: &mut Vec<u8>,
    ) {
        if let Value::Array(arr) = v {
            out.push(b'[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                if let Some(label_obj) = item.as_object() {
                    let label_path = parent_path.with_step(PathStep::Labels(i));
                    if let Some(label_ref) = index.labels.get(&label_path) {
                        write_label_object(label_ref, label_obj, out);
                    } else {
                        write_json_value(out, item);
                    }
                } else {
                    write_json_value(out, item);
                }
            }
            out.push(b']');
        } else {
            write_json_value(out, v);
        }
    }

    fn write_edge_object(
        &self,
        edge: &ElkEdgeRef,
        json_obj: &Map<String, Value>,
        path: &JsonPath,
        index: &StreamIndex,
        out: &mut Vec<u8>,
    ) {
        let ekey = edge_key(edge);
        let (sections, junction_points, containing_node) = {
            let mut e = edge.borrow_mut();
            let cn = e.containing_node();
            let sections = {
                let list = e.sections();
                if list.is_empty() {
                    Vec::new()
                } else {
                    list.iter().cloned().collect::<Vec<_>>()
                }
            };
            let props = e.element().properties();
            let jps = if !props.is_empty()
                && props.has_property(CoreOptions::JUNCTION_POINTS)
            {
                props.get_property(CoreOptions::JUNCTION_POINTS)
            } else {
                None
            };
            (sections, jps, cn)
        };

        let container_node = if self.edge_original_parent.contains_key(&ekey) {
            containing_node.as_ref().filter(|node| {
                node.borrow_mut()
                    .connectable()
                    .shape()
                    .graph_element()
                    .identifier()
                    .is_some()
            })
        } else {
            None
        };
        let has_container = container_node.is_some();
        let has_jps = junction_points.as_ref().is_some_and(|jps| !jps.is_empty());
        let has_sections = !sections.is_empty();

        // Build compact sorted list of injected edge keys (lexicographical: container < junctionPoints < sections).
        let mut injected_keys: [&str; 3] = ["", "", ""];
        let mut inj_len = 0usize;
        if has_container {
            injected_keys[inj_len] = "container";
            inj_len += 1;
        }
        if has_jps {
            injected_keys[inj_len] = "junctionPoints";
            inj_len += 1;
        }
        if has_sections {
            injected_keys[inj_len] = "sections";
            inj_len += 1;
        }

        let write_injected = |key: &str, out: &mut Vec<u8>| match key {
            "container" => {
                out.extend_from_slice(b"\"container\":");
                let mut cn = container_node.unwrap().borrow_mut();
                let id = cn
                    .connectable()
                    .shape()
                    .graph_element()
                    .identifier()
                    .unwrap();
                write_json_str(out, id);
            }
            "junctionPoints" => {
                out.extend_from_slice(b"\"junctionPoints\":[");
                let jps = junction_points.as_ref().unwrap();
                for (i, jp) in jps.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    write_point(out, jp.x, jp.y);
                }
                out.push(b']');
            }
            "sections" => {
                out.extend_from_slice(b"\"sections\":[");
                for (sec_idx, section) in sections.iter().enumerate() {
                    if sec_idx > 0 {
                        out.push(b',');
                    }
                    self.write_edge_section(section, ekey, sec_idx, out);
                }
                out.push(b']');
            }
            _ => unreachable!(),
        };

        let mut inj_idx = 0usize;
        let mut first = true;
        out.push(b'{');
        for (k, v) in json_obj {
            while inj_idx < inj_len && injected_keys[inj_idx] < k.as_str() {
                if !first {
                    out.push(b',');
                }
                first = false;
                write_injected(injected_keys[inj_idx], out);
                inj_idx += 1;
            }
            if !first {
                out.push(b',');
            }
            first = false;
            if inj_idx < inj_len && injected_keys[inj_idx] == k.as_str() {
                write_injected(injected_keys[inj_idx], out);
                inj_idx += 1;
                continue;
            }
            write_json_str(out, k);
            out.push(b':');
            if k.as_str() == "labels" {
                self.write_labels_array(v, path, index, out);
            } else {
                write_json_value(out, v);
            }
        }
        while inj_idx < inj_len {
            if !first {
                out.push(b',');
            }
            first = false;
            write_injected(injected_keys[inj_idx], out);
            inj_idx += 1;
        }
        out.push(b'}');
    }

    fn write_edge_section(
        &self,
        section: &ElkEdgeSectionRef,
        ekey: usize,
        sec_idx: usize,
        out: &mut Vec<u8>,
    ) {
        // Sorted key order matches BTreeMap:
        // bendPoints < endPoint < id < incomingSections < incomingShape < outgoingSections < outgoingShape < startPoint
        let mut sec = section.borrow_mut();
        out.push(b'{');
        let mut first = true;

        {
            let bends = sec.bend_points();
            if !bends.is_empty() {
                out.extend_from_slice(b"\"bendPoints\":[");
                for (i, bend) in bends.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    let br = bend.borrow();
                    write_point(out, br.x(), br.y());
                }
                out.push(b']');
                first = false;
            }
        }

        if !first {
            out.push(b',');
        }
        out.extend_from_slice(b"\"endPoint\":");
        write_point(out, sec.end_x(), sec.end_y());

        out.extend_from_slice(b",\"id\":");
        if let Some(sec_id) = sec.identifier() {
            write_json_str(out, sec_id);
        } else {
            match self.edge_ids_by_key.get(&ekey) {
                Some(JsonId::String(eid))
                    if eid.bytes().all(|b| b >= 0x20 && b != b'"' && b != b'\\') =>
                {
                    out.push(b'"');
                    out.extend_from_slice(eid.as_bytes());
                    out.extend_from_slice(b"_s");
                    write_u64(out, sec_idx as u64);
                    out.push(b'"');
                }
                Some(JsonId::String(eid)) => {
                    let s = format!("{eid}_s{sec_idx}");
                    write_json_str(out, &s);
                }
                Some(JsonId::Int(eid)) => {
                    out.push(b'"');
                    write_i64(out, *eid);
                    out.extend_from_slice(b"_s");
                    write_u64(out, sec_idx as u64);
                    out.push(b'"');
                }
                None => {
                    out.extend_from_slice(b"\"_s");
                    write_u64(out, sec_idx as u64);
                    out.push(b'"');
                }
            }
        }

        let start_x = sec.start_x();
        let start_y = sec.start_y();
        let incoming_shape = sec.incoming_shape();
        let outgoing_shape = sec.outgoing_shape();
        let incoming_sections = sec.incoming_sections();
        let outgoing_sections = sec.outgoing_sections();
        drop(sec);

        if !incoming_sections.is_empty() {
            out.extend_from_slice(b",\"incomingSections\":[");
            let mut wrote = false;
            for inc_sec in &incoming_sections {
                if let Some(id) = self.id_by_edge_section_ref(inc_sec) {
                    if wrote {
                        out.push(b',');
                    }
                    write_json_id(out, id);
                    wrote = true;
                }
            }
            out.push(b']');
        }

        if let Some(shape) = incoming_shape.as_ref() {
            if let Some(id) = self.id_by_element_ref(shape) {
                out.extend_from_slice(b",\"incomingShape\":");
                write_json_id(out, id);
            }
        }

        if !outgoing_sections.is_empty() {
            out.extend_from_slice(b",\"outgoingSections\":[");
            let mut wrote = false;
            for out_sec in &outgoing_sections {
                if let Some(id) = self.id_by_edge_section_ref(out_sec) {
                    if wrote {
                        out.push(b',');
                    }
                    write_json_id(out, id);
                    wrote = true;
                }
            }
            out.push(b']');
        }

        if let Some(shape) = outgoing_shape.as_ref() {
            if let Some(id) = self.id_by_element_ref(shape) {
                out.extend_from_slice(b",\"outgoingShape\":");
                write_json_id(out, id);
            }
        }

        out.extend_from_slice(b",\"startPoint\":");
        write_point(out, start_x, start_y);
        out.push(b'}');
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
        self.uncontained_edges.clear();
        self.global_x_map.get_mut().clear();
        self.global_y_map.get_mut().clear();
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
            let count = children.len();
            if count > 0 {
                self.node_id_map.reserve_strings(count);
                self.node_ids_by_key.reserve(count);
                self.node_ptr_map.reserve(count);
            }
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
        let identifier = self.register_node(&node, json_node, path.clone())?;

        {
            let mut node_mut = node.borrow_mut();
            let shape = node_mut.connectable().shape();
            if let Some(identifier) = identifier {
                shape.graph_element().set_identifier(Some(identifier));
            }
            {
                let props = shape.graph_element().properties_mut();
                self.transform_properties(json_node, props)?;
                self.transform_individual_spacings(json_node, props)?;
            }
            self.transform_shape_layout(json_node, shape)?;
        }
        self.transform_ports(json_node, &node, path)?;
        self.transform_labels(json_node, ElkGraphElementRef::Node(node.clone()), path)?;
        self.transform_child_nodes(json_node, &node, path)?;

        Ok(node)
    }

    fn transform_edges(&mut self, json_obj: &Map<String, Value>) -> JsonResult<()> {
        let id_value = json_obj.get("id").ok_or_else(|| {
            JsonImportError::from(JsonImportException::new("Every element must have an id."))
        })?;
        let node = match self.node_id_map.get_value(id_value)?.cloned() {
            Some(node) => node,
            None => {
                return Err(JsonImportError::from(JsonImportException::new(format!(
                    "Unable to find elk node for json object '{}' Panic!",
                    id_save_text(json_obj)?
                ))));
            }
        };
        let node_path = self
            .node_ptr_map
            .get(&node_key(&node))
            .cloned()
            .unwrap_or_default();

        if let Some(edges) = JsonAdapter::opt_json_array(json_obj, "edges") {
            let count = edges.len();
            if count > 0 {
                self.edge_ids_by_key.reserve(count);
                self.edge_ptr_map.reserve(count);
                self.edge_original_parent.reserve(count);
            }
            for (index, edge_value) in edges.iter().enumerate() {
                if let Some(edge_obj) = edge_value.as_object() {
                    let edge_path = node_path.with_step(PathStep::Edges(index));
                    let edge = if JsonAdapter::has_key(edge_obj, "sources")
                        || JsonAdapter::has_key(edge_obj, "targets")
                    {
                        self.transform_edge(edge_obj, &node, &edge_path)?
                    } else {
                        self.transform_primitive_edge(edge_obj, &node, &edge_path)?
                    };
                    ElkGraphUtil::update_containment(&edge);
                    if edge.borrow().containing_node().is_none() {
                        self.uncontained_edges.push(edge);
                    }
                }
            }
        }

        if let Some(children) = JsonAdapter::opt_json_array(json_obj, "children") {
            for child_value in children.iter() {
                if let Some(child_obj) = child_value.as_object() {
                    ensure_sufficient_stack(|| self.transform_edges(child_obj))?;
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
    ) -> JsonResult<ElkEdgeRef> {
        let edge = ElkGraphUtil::create_edge(Some(parent.clone()));
        let identifier = self.register_edge(&edge, parent, json_edge, path.clone())?;

        if let Some(identifier) = identifier {
            edge.borrow_mut().element().set_identifier(Some(identifier));
        }

        // Java reads the id of the source node (a missing one is the id `null`, which fails) and
        // of the source port before it checks them.
        let source_node = self
            .node_id_map
            .get_value(json_edge.get("source").unwrap_or(&Value::Null))?
            .cloned();
        let source_port = if let Some(port_value) = json_edge.get("sourcePort") {
            self.port_id_map.get_value(port_value)?.cloned()
        } else {
            None
        };
        let Some(source_node) = source_node else {
            return Err(edge_import_error(
                "An edge must have a source node",
                json_edge,
            ));
        };

        if let Some(port) = source_port.as_ref() {
            if port
                .borrow()
                .parent()
                .map(|p| !Rc::ptr_eq(&p, &source_node))
                .unwrap_or(true)
            {
                return Err(edge_import_error(
                    "The source port of an edge must be a port of the edge's source node",
                    json_edge,
                ));
            }
            ElkEdge::add_source(&edge, ElkConnectableShapeRef::Port(port.clone()));
        } else {
            ElkEdge::add_source(&edge, ElkConnectableShapeRef::Node(source_node.clone()));
        }

        let target_node = self
            .node_id_map
            .get_value(json_edge.get("target").unwrap_or(&Value::Null))?
            .cloned();
        let target_port = if let Some(port_value) = json_edge.get("targetPort") {
            self.port_id_map.get_value(port_value)?.cloned()
        } else {
            None
        };
        let Some(target_node) = target_node else {
            return Err(edge_import_error(
                "An edge must have a target node",
                json_edge,
            ));
        };

        if let Some(port) = target_port.as_ref() {
            if port
                .borrow()
                .parent()
                .map(|p| !Rc::ptr_eq(&p, &target_node))
                .unwrap_or(true)
            {
                return Err(edge_import_error(
                    "The target port of an edge must be a port of the edge's target node",
                    json_edge,
                ));
            }
            ElkEdge::add_target(&edge, ElkConnectableShapeRef::Port(port.clone()));
        } else {
            ElkEdge::add_target(&edge, ElkConnectableShapeRef::Node(target_node.clone()));
        }

        if edge.borrow().sources_ro().is_empty() || edge.borrow().targets_ro().is_empty() {
            return Err(edge_import_error(
                "An edge must have at least one source and one target",
                json_edge,
            ));
        }

        with_edge_properties_mut(&edge, |props| self.transform_properties(json_edge, props))?;
        self.transform_primitive_edge_layout(json_edge, &edge)?;
        self.transform_labels(json_edge, ElkGraphElementRef::Edge(edge.clone()), path)?;

        Ok(edge)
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
    ) -> JsonResult<ElkEdgeRef> {
        let edge = ElkGraphUtil::create_edge(Some(parent.clone()));
        let identifier = self.register_edge(&edge, parent, json_edge, path.clone())?;

        if let Some(identifier) = identifier {
            edge.borrow_mut().element().set_identifier(Some(identifier));
        }

        if let Some(sources) = JsonAdapter::opt_json_array(json_edge, "sources") {
            for source_value in sources {
                let shape = self.shape_by_value(source_value)?;
                ElkEdge::add_source(&edge, shape);
            }
        }

        if let Some(targets) = JsonAdapter::opt_json_array(json_edge, "targets") {
            for target_value in targets {
                let shape = self.shape_by_value(target_value)?;
                ElkEdge::add_target(&edge, shape);
            }
        }

        {
            let mut edge_mut = edge.borrow_mut();
            if edge_mut.sources_ro().is_empty() || edge_mut.targets_ro().is_empty() {
                return Err(edge_import_error(
                    "An edge must have at least one source and one target",
                    json_edge,
                ));
            }
            self.transform_properties(json_edge, edge_mut.element().properties_mut())?;
        }
        self.transform_edge_sections(json_edge, &edge, path)?;
        self.transform_labels(json_edge, ElkGraphElementRef::Edge(edge.clone()), path)?;

        Ok(edge)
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
        let mut incoming_identifiers: Vec<(ElkEdgeSectionRef, Vec<JsonId>)> = Vec::new();
        let mut outgoing_identifiers: Vec<(ElkEdgeSectionRef, Vec<JsonId>)> = Vec::new();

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
                        let mut ids = Vec::with_capacity(incoming_sections.len());
                        for id_value in incoming_sections {
                            ids.push(JsonAdapter::as_id(id_value)?);
                        }
                        if !ids.is_empty() {
                            incoming_identifiers.push((section.clone(), ids));
                        }
                    }

                    if let Some(outgoing_sections) =
                        JsonAdapter::opt_json_array(section_obj, "outgoingSections")
                    {
                        let mut ids = Vec::with_capacity(outgoing_sections.len());
                        for id_value in outgoing_sections {
                            ids.push(JsonAdapter::as_id(id_value)?);
                        }
                        if !ids.is_empty() {
                            outgoing_identifiers.push((section.clone(), ids));
                        }
                    }

                    self.transform_authored_properties(
                        section_obj,
                        section.borrow_mut().properties_mut(),
                    )?;
                }
            }
        }

        for (section, ids) in incoming_identifiers {
            for id in ids {
                let referenced = self.edge_section_id_map.get(&id).ok_or_else(|| {
                    edge_import_error(
                        &format!("Referenced edge section does not exist: {}", id.as_string()),
                        json_edge,
                    )
                })?;
                ElkEdgeSection::add_incoming_section(&section, referenced);
            }
        }

        for (section, ids) in outgoing_identifiers {
            for id in ids {
                let referenced = self.edge_section_id_map.get(&id).ok_or_else(|| {
                    edge_import_error(
                        &format!("Referenced edge section does not exist: {}", id.as_string()),
                        json_edge,
                    )
                })?;
                ElkEdgeSection::add_outgoing_section(&section, referenced);
            }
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
            defaults.visit_effective(json_obj, |key, value, is_default| {
                let value_str = JsonAdapter::string_val(value)?;
                self.set_option(properties, key, &value_str);
                if is_default && defaults.is_crossing_minimization_group_id(key) {
                    // elkjs parses a global option once and gives every element the same
                    // value object. `ModelOrderBarycenterHeuristic` tells groups apart by
                    // the identity of that object.
                    properties.set_property(
                        InternalProperties::CROSSING_MINIMIZATION_GROUP_ID_IS_SHARED,
                        Some(true),
                    );
                }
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

    /// The option data that `set_option` gives the JSON option key `key`
    /// (`get_option_data_by_suffix`: the id, a suffix of it such as `elk.hierarchyHandling`, or
    /// a legacy id), from the cache of `set_option`.
    fn with_option_data<R>(&self, key: &str, f: impl FnOnce(Option<&LayoutOptionData>) -> R) -> R {
        let mut cache = self.option_data.borrow_mut();
        if !cache.contains_key(key) {
            cache.insert(
                key.to_owned(),
                CachedOption {
                    metadata: LayoutMetaDataService::get_instance().get_option_data_by_suffix(key),
                    scalars: FxHashMap::default(),
                },
            );
        }
        f(cache[key].metadata.as_ref())
    }

    /// The options of a JSON element that the adjustments after the layout read, under any key
    /// that `set_option` takes for them. `transform_authored_properties` applies the keys in
    /// the order of the map, and `set_option` keeps the value of an earlier key when it cannot
    /// parse the value of a later one (as Java `setOption`), so the value of an option is the
    /// last one that parses.
    fn node_option_values<'v>(&self, json_obj: &'v Map<String, Value>) -> NodeOptionValues<'v> {
        let mut values = NodeOptionValues::default();
        let Some(options) = JsonAdapter::opt_json_object(json_obj, "layoutOptions")
            .or_else(|| JsonAdapter::opt_json_object(json_obj, "properties"))
        else {
            return values;
        };
        for (key, value) in options {
            self.with_option_data(key, |data| {
                let Some(data) = data else {
                    return;
                };
                let id = data.id();
                let slot = if id == CoreOptions::HIERARCHY_HANDLING.id() {
                    &mut values.hierarchy_handling
                } else if id == CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE.id() {
                    &mut values.inside_self_loops_activate
                } else if id == CoreOptions::NODE_SIZE_CONSTRAINTS.id() {
                    &mut values.node_size_constraints
                } else if id == CoreOptions::PORT_CONSTRAINTS.id() {
                    &mut values.port_constraints
                } else {
                    return;
                };
                if JsonAdapter::string_val(value).is_ok_and(|text| data.parse_value(&text).is_some())
                {
                    *slot = Some(value);
                }
            });
        }
        values
    }

    /// Whether `elk.hierarchyHandling` of the JSON element is `INCLUDE_CHILDREN`, read like
    /// `set_option` reads it: under any key for the option, and a number as the ordinal
    /// (`JsonAdapter::string_val`), as in Java and in the stream and binary paths.
    fn has_include_children_option(&self, json_obj: &Map<String, Value>) -> bool {
        self.node_option_values(json_obj)
            .hierarchy_handling
            .and_then(|value| JsonAdapter::string_val(value).ok())
            .is_some_and(|text| is_include_children_option(&text))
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
                    scalars: FxHashMap::default(),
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
        let identifier = self.register_port(&port, json_port, path.clone())?;

        {
            let mut port_mut = port.borrow_mut();
            let shape = port_mut.connectable().shape();
            if let Some(identifier) = identifier {
                shape.graph_element().set_identifier(Some(identifier));
            }
            self.transform_properties(json_port, shape.graph_element().properties_mut())?;
            self.transform_shape_layout(json_port, shape)?;
        }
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

    fn shape_by_value(&self, value: &Value) -> JsonResult<ElkConnectableShapeRef> {
        if let Value::String(text) = value {
            if let Some(node) = self.node_id_map.get_str(text.as_str()) {
                return Ok(ElkConnectableShapeRef::Node(node.clone()));
            }
            if let Some(port) = self.port_id_map.get_str(text.as_str()) {
                return Ok(ElkConnectableShapeRef::Port(port.clone()));
            }
            return Err(JsonImportError::from(JsonImportException::new(format!(
                "Referenced shape does not exist: {text}"
            ))));
        }
        let id = JsonAdapter::as_id(value)?;
        self.shape_by_id(&id)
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
    ) -> JsonResult<Option<String>> {
        let id = JsonAdapter::get_id(json_obj)?;
        let identifier = match &id {
            JsonId::String(s) => Some(s.clone()),
            JsonId::Int(_) => JsonAdapter::id_save(json_obj)?,
        };
        let key = node_key(node);
        self.node_id_map.insert(id.clone(), node.clone());
        self.node_ids_by_key.insert(key, id);
        self.node_ptr_map.insert(key, path);
        Ok(identifier)
    }

    fn register_port(
        &mut self,
        port: &ElkPortRef,
        json_obj: &Map<String, Value>,
        path: JsonPath,
    ) -> JsonResult<Option<String>> {
        let id = JsonAdapter::get_id(json_obj)?;
        let identifier = match &id {
            JsonId::String(s) => Some(s.clone()),
            JsonId::Int(_) => JsonAdapter::id_save(json_obj)?,
        };
        let key = port_key(port);
        self.port_id_map.insert(id.clone(), port.clone());
        self.port_ids_by_key.insert(key, id);
        self.port_ptr_map.insert(key, path);
        Ok(identifier)
    }

    fn register_edge(
        &mut self,
        edge: &ElkEdgeRef,
        parent: &ElkNodeRef,
        json_obj: &Map<String, Value>,
        path: JsonPath,
    ) -> JsonResult<Option<String>> {
        let id = JsonAdapter::get_id(json_obj)?;
        let identifier = match &id {
            JsonId::String(s) => Some(s.clone()),
            JsonId::Int(_) => JsonAdapter::id_save(json_obj)?,
        };
        let key = edge_key(edge);
        self.edge_ids_by_key.insert(key, id);
        self.edge_ptr_map.insert(key, path);
        self.edge_original_parent.insert(key, parent.clone());
        Ok(identifier)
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

    fn transfer_nodes_and_ports(
        &mut self,
        root: &ElkNodeRef,
        json_root: &mut Value,
    ) -> JsonResult<()> {
        let mut stack = vec![root.clone()];
        while let Some(node) = stack.pop() {
            self.transfer_layout_node(&node, json_root)?;
            let (ports, children) = {
                let mut n = node.borrow_mut();
                let ports = if n.ports().is_empty() {
                    Vec::new()
                } else {
                    n.ports().iter().cloned().collect()
                };
                let children = if n.children().is_empty() {
                    Vec::new()
                } else {
                    n.children().iter().cloned().collect()
                };
                (ports, children)
            };
            for port in ports {
                self.transfer_layout_port(&port, json_root)?;
            }
            stack.extend(children);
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
            let (labels, ports, edges, children) = {
                let mut n = node.borrow_mut();
                let labels = {
                    let list = n.connectable().shape().graph_element().labels();
                    if list.is_empty() {
                        Vec::new()
                    } else {
                        list.iter().cloned().collect()
                    }
                };
                let ports = if n.ports().is_empty() {
                    Vec::new()
                } else {
                    n.ports().iter().cloned().collect()
                };
                let edges = if n.contained_edges().is_empty() {
                    Vec::new()
                } else {
                    n.contained_edges().iter().cloned().collect()
                };
                let children = if n.children().is_empty() {
                    Vec::new()
                } else {
                    n.children().iter().cloned().collect()
                };
                (labels, ports, edges, children)
            };
            for label in labels {
                self.transfer_layout_label(&label, json_root)?;
            }
            for port in ports {
                let port_labels: Vec<ElkLabelRef> = {
                    let mut p = port.borrow_mut();
                    let list = p.connectable().shape().graph_element().labels();
                    if list.is_empty() {
                        Vec::new()
                    } else {
                        list.iter().cloned().collect()
                    }
                };
                for label in port_labels {
                    self.transfer_layout_label(&label, json_root)?;
                }
            }
            for edge in edges {
                self.transfer_layout_edge(&edge, json_root)?;
                let edge_labels: Vec<ElkLabelRef> = {
                    let mut e = edge.borrow_mut();
                    let list = e.element().labels();
                    if list.is_empty() {
                        Vec::new()
                    } else {
                        list.iter().cloned().collect()
                    }
                };
                for label in edge_labels {
                    self.transfer_layout_label(&label, json_root)?;
                }
            }
            stack.extend(children);
        }
        Ok(())
    }

    fn transfer_layout_node(&mut self, node: &ElkNodeRef, json_root: &mut Value) -> JsonResult<()> {
        let nkey = node_key(node);
        let path = self
            .node_ptr_map
            .get(&nkey)
            .ok_or_else(|| JsonImportException::new("Node did not exist in input."))?
            .clone();
        let json_obj = json_object_mut(json_root, &path)?;

        let (nx, ny, node_width, node_height, shape_opt, edge_opt, parent_opt) = {
            let mut node_mut = node.borrow_mut();
            let parent = if !self.shape_coords_map.is_empty() || !self.edge_coords_map.is_empty() {
                node_mut.parent().map(ElkGraphElementRef::Node)
            } else {
                None
            };
            let shape = node_mut.connectable().shape();
            let x = shape.x();
            let y = shape.y();
            let w = shape.width();
            let h = shape.height();
            let props = shape.graph_element().properties();
            let (s_opt, e_opt) = if props.is_empty() {
                (None, None)
            } else {
                (
                    resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS),
                    resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS),
                )
            };
            (x, y, w, h, s_opt, e_opt, parent)
        };

        if shape_opt.is_some()
            || edge_opt.is_some()
            || !self.shape_coords_map.is_empty()
            || !self.edge_coords_map.is_empty()
        {
            let parent = parent_opt.or_else(|| node.borrow().parent().map(ElkGraphElementRef::Node));
            self.record_coordinate_modes_from_opts(nkey, shape_opt, edge_opt, parent.as_ref());
            self.transfer_xywh_to_json(nx, ny, node_width, node_height, json_obj, parent.as_ref());
        } else {
            set_json_number(json_obj, "x", nx);
            set_json_number(json_obj, "y", ny);
            set_json_number(json_obj, "width", node_width);
            set_json_number(json_obj, "height", node_height);
        }

        let options = self.node_option_values(json_obj);
        let inside_self_loops_active = options
            .inside_self_loops_activate
            .and_then(parse_bool_layout_option)
            .unwrap_or(false);
        let maybe_passthrough = !inside_self_loops_active
            && !self.root_has_include_children_hint()
            && (node_height - 24.0).abs() <= 1e-9
            && ((node_width - 24.0).abs() <= 1e-9 || (node_width - 64.0).abs() <= 1e-9);
        let needs_fixed_order_check = options
            .node_size_constraints
            .and_then(Value::as_str)
            .is_some_and(size_constraints_have_ports_and_port_labels);

        if !inside_self_loops_active && !maybe_passthrough && !needs_fixed_order_check {
            return Ok(());
        }

        let has_explicit_size_constraints = options.node_size_constraints.is_some();
        let has_explicit_port_constraints = options.port_constraints.is_some();
        let port_constraints = options
            .port_constraints
            .and_then(parse_port_constraints_layout_option)
            .unwrap_or(PortConstraints::Undefined);

        if (inside_self_loops_active || maybe_passthrough) && !has_explicit_size_constraints {
            let (children_len, single_child_geom) = {
                let mut node_mut = node.borrow_mut();
                let children = node_mut.children();
                let len = children.len();
                let geom = if len == 1 {
                    children.get(0).map(|c| {
                        let mut cr = c.borrow_mut();
                        let s = cr.connectable().shape();
                        (s.x(), s.y(), s.width(), s.height())
                    })
                } else {
                    None
                };
                (len, geom)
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

                let mut node_mut = node.borrow_mut();
                let ports = node_mut.ports();
                let all_zero = !ports.is_empty()
                    && ports.iter().all(|port| {
                        let mut port_ref = port.borrow_mut();
                        let shape = port_ref.connectable().shape();
                        let side = shape
                            .graph_element()
                            .properties_mut()
                            .get_property(CoreOptions::PORT_SIDE)
                            .unwrap_or(PortSide::Undefined);
                        analyze_port(shape.width(), shape.height(), shape.x(), shape.y(), side)
                    });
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
                self.inside_self_loop_node_x_delta.insert(nkey, delta);
                if let Some(parent_node) = node.borrow().parent() {
                    if should_compact_passthrough_node {
                        self.passthrough_compacted_parent_keys
                            .push(node_key(&parent_node));
                    } else if should_compact_inside_self_loop_node {
                        let parent_has_single_child = parent_node.borrow_mut().children().len() == 1;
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
                self.compacted_vertical_node_y_delta.insert(nkey, delta);
                if let Some(parent_node) = node.borrow().parent() {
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
        let pkey = port_key(port);
        let path = self
            .port_ptr_map
            .get(&pkey)
            .ok_or_else(|| JsonImportException::new("Port did not exist in input."))?
            .clone();
        let json_obj = json_object_mut(json_root, &path)?;

        let (px, py, pw, ph, shape_opt, edge_opt, parent_node) = {
            let mut port_mut = port.borrow_mut();
            let parent = port_mut.parent();
            let shape = port_mut.connectable().shape();
            let (x, y, w, h) = (shape.x(), shape.y(), shape.width(), shape.height());
            let props = shape.graph_element().properties();
            let (s_opt, e_opt) = if props.is_empty() {
                (None, None)
            } else {
                (
                    resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS),
                    resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS),
                )
            };
            (x, y, w, h, s_opt, e_opt, parent)
        };

        if shape_opt.is_some()
            || edge_opt.is_some()
            || !self.shape_coords_map.is_empty()
            || !self.edge_coords_map.is_empty()
        {
            let parent = parent_node.clone().map(ElkGraphElementRef::Node);
            self.record_coordinate_modes_from_opts(pkey, shape_opt, edge_opt, parent.as_ref());
            self.transfer_xywh_to_json(px, py, pw, ph, json_obj, parent.as_ref());
        } else {
            set_json_number(json_obj, "x", px);
            set_json_number(json_obj, "y", py);
            set_json_number(json_obj, "width", pw);
            set_json_number(json_obj, "height", ph);
        }

        if self.inside_self_loop_node_x_delta.is_empty()
            && self.compacted_vertical_node_y_delta.is_empty()
        {
            return Ok(());
        }

        if let Some(parent_node) = parent_node {
            let parent_key = node_key(&parent_node);
            if let Some(&delta) = self.inside_self_loop_node_x_delta.get(&parent_key) {
                let side = {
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
                        json_obj.insert("x".to_string(), f64_to_json(x - delta));
                        self.shifted_east_port_x_delta.insert(pkey, delta);
                    }
                }
            }
            if let Some(&delta) = self.compacted_vertical_node_y_delta.get(&parent_key) {
                let side = {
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
                        json_obj.insert("y".to_string(), f64_to_json(y - delta));
                        self.shifted_south_port_y_delta.insert(pkey, delta);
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

        let has_shifted_ports = !self.shifted_east_port_x_delta.is_empty()
            || !self.shifted_south_port_y_delta.is_empty();

        let (sections, is_self_loop, junction_points, containing_node, shape_opt, edge_opt) = {
            let mut edge_mut = edge.borrow_mut();
            let containing_node = edge_mut.containing_node();
            let sections = {
                let list = edge_mut.sections();
                if list.is_empty() {
                    Vec::new()
                } else {
                    list.iter().cloned().collect::<Vec<_>>()
                }
            };
            let is_self_loop = if !sections.is_empty() && has_shifted_ports {
                let source = edge_mut
                    .sources_ro()
                    .get(0)
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node);
                let target = edge_mut
                    .targets_ro()
                    .get(0)
                    .as_ref()
                    .and_then(ElkGraphUtil::connectable_shape_to_node);
                matches!((source, target), (Some(s), Some(t)) if Rc::ptr_eq(&s, &t))
            } else {
                false
            };
            let props = edge_mut.element().properties();
            let (jps, s_opt, e_opt) = if props.is_empty() {
                (None, None, None)
            } else {
                let jps = if props.has_property(CoreOptions::JUNCTION_POINTS) {
                    props.get_property(CoreOptions::JUNCTION_POINTS)
                } else {
                    None
                };
                let s_opt = resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS);
                let e_opt = resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS);
                (jps, s_opt, e_opt)
            };
            (sections, is_self_loop, jps, containing_node, s_opt, e_opt)
        };

        if shape_opt.is_some()
            || edge_opt.is_some()
            || !self.shape_coords_map.is_empty()
            || !self.edge_coords_map.is_empty()
        {
            let parent = self
                .edge_original_parent
                .get(&ekey)
                .cloned()
                .map(ElkGraphElementRef::Node);
            self.record_coordinate_modes_from_opts(ekey, shape_opt, edge_opt, parent.as_ref());
        }

        // Compute edge coordinate adjustment ONCE for all sections, bend points, and junction points.
        let mut edge_adjust_cache: Option<EdgeAdjust> = None;
        let trace_edge_adjust = ElkTrace::global().json_edge_adjust;

        let mut json_sections = Vec::with_capacity(sections.len());
        if !sections.is_empty() {
            let adj = self.compute_edge_adjust_with(edge, ekey, containing_node.as_ref())?;
            let mut edge_id_cache: Option<String> = None;
            for (index, section) in sections.iter().enumerate() {
                let mut sec = section.borrow_mut();
                let mut json_section_obj = if let Some(sec_path) =
                    self.edge_section_ptr_map.get(&edge_section_key(section))
                {
                    json_object_clone(json_root, sec_path).unwrap_or_default()
                } else {
                    let fallback_section_id = sec
                        .identifier()
                        .map(ToString::to_string)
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

                let start_x = sec.start_x();
                let start_y = sec.start_y();
                let end_x = sec.end_x();
                let end_y = sec.end_y();
                let incoming_shape = sec.incoming_shape();
                let outgoing_shape = sec.outgoing_shape();
                let incoming_sections = sec.incoming_sections();
                let outgoing_sections = sec.outgoing_sections();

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

                let bends = sec.bend_points();
                if !bends.is_empty() {
                    let mut json_bends = Vec::with_capacity(bends.len());
                    for bend in bends.iter() {
                        let br = bend.borrow();
                        json_bends.push(point_object(
                            apply_edge_x(&adj, br.x()),
                            br.y() + adj.offset_y,
                        ));
                    }
                    json_section_obj.insert("bendPoints".to_string(), Value::Array(json_bends));
                }
                drop(sec);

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

        let container_id = if let Some(parent) = self.edge_original_parent.get(&ekey) {
            if self.edge_coords_mode_by_key(node_key(parent)) == EdgeCoords::Container {
                containing_node.as_ref().and_then(|node| {
                    node.borrow_mut()
                        .connectable()
                        .shape()
                        .graph_element()
                        .identifier()
                        .map(|v| v.to_string())
                })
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
                    None => self.compute_edge_adjust_with(edge, ekey, containing_node.as_ref())?,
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
            if let Some(slot) = json_obj.get_mut("sections") {
                *slot = Value::Array(json_sections);
            } else {
                json_obj.insert("sections".to_string(), Value::Array(json_sections));
            }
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
        let lkey = label_key(label);
        let path = self
            .label_ptr_map
            .get(&lkey)
            .ok_or_else(|| JsonImportException::new("Label did not exist in input."))?
            .clone();
        let json_obj = json_object_mut(json_root, &path)?;

        let (lx, ly, lw, lh, shape_opt, edge_opt) = {
            let mut label_mut = label.borrow_mut();
            let shape = label_mut.shape();
            let (x, y, w, h) = (shape.x(), shape.y(), shape.width(), shape.height());
            let props = shape.graph_element().properties();
            let (s_opt, e_opt) = if props.is_empty() {
                (None, None)
            } else {
                (
                    resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS),
                    resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS),
                )
            };
            (x, y, w, h, s_opt, e_opt)
        };

        if shape_opt.is_some()
            || edge_opt.is_some()
            || !self.shape_coords_map.is_empty()
            || !self.edge_coords_map.is_empty()
            || !self.inside_self_loop_node_x_delta.is_empty()
        {
            let parent = label.borrow().parent();
            self.record_coordinate_modes_from_opts(lkey, shape_opt, edge_opt, parent.as_ref());
            self.transfer_xywh_to_json(lx, ly, lw, lh, json_obj, parent.as_ref());
        } else {
            set_json_number(json_obj, "x", lx);
            set_json_number(json_obj, "y", ly);
            set_json_number(json_obj, "width", lw);
            set_json_number(json_obj, "height", lh);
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

        let mut seen = FxHashSet::default();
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
                parent_obj.insert("width".to_string(), f64_to_json(candidate_width));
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

        let mut seen = FxHashSet::default();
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
                        child_obj
                            .insert("y".to_string(), f64_to_json(original_y - cumulative_shift));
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
                        f64_to_json((current_height - total_shift).max(0.0)),
                    );
                }
            }
        }

        Ok(())
    }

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

    fn adjust_parent_x(&self, parent: &ElkGraphElementRef, x: f64) -> f64 {
        match parent {
            ElkGraphElementRef::Edge(edge) => self.adjust_edge_x(edge, x).unwrap_or(x),
            _ => match self.shape_coords_mode(parent) {
                ShapeCoords::Root => x + self.resolve_global_xy(parent).0,
                _ => x,
            },
        }
    }

    fn adjust_parent_y(&self, parent: &ElkGraphElementRef, y: f64) -> f64 {
        match parent {
            ElkGraphElementRef::Edge(edge) => self.adjust_edge_y(edge, y).unwrap_or(y),
            _ => match self.shape_coords_mode(parent) {
                ShapeCoords::Root => y + self.resolve_global_xy(parent).1,
                _ => y,
            },
        }
    }

    fn compute_edge_adjust_with(
        &self,
        edge: &ElkEdgeRef,
        ekey: usize,
        containing_node: Option<&ElkNodeRef>,
    ) -> JsonResult<EdgeAdjust> {
        let containing_node =
            containing_node.ok_or_else(|| JsonImportException::new("Edge has no container."))?;

        if self.edge_coords_map.is_empty() && self.inside_self_loop_node_x_delta.is_empty() {
            return Ok(EdgeAdjust {
                offset_x: 0.0,
                offset_y: 0.0,
                self_loop_x_delta: None,
            });
        }

        let original_parent = self.edge_original_parent.get(&ekey);
        let mode = original_parent
            .map(|parent| self.edge_coords_mode_by_key(node_key(parent)))
            .unwrap_or(EdgeCoords::Container);

        let (offset_x, offset_y) = match mode {
            EdgeCoords::Root => {
                self.resolve_global_xy(&ElkGraphElementRef::Node(containing_node.clone()))
            }
            EdgeCoords::Parent => {
                let orig_parent = original_parent.ok_or_else(|| {
                    JsonImportException::new("Edge has no original parent.")
                })?;
                let (cx, cy) = self
                    .resolve_global_xy(&ElkGraphElementRef::Node(containing_node.clone()));
                let (ox, oy) =
                    self.resolve_global_xy(&ElkGraphElementRef::Node(orig_parent.clone()));
                (cx - ox, cy - oy)
            }
            _ => (0.0, 0.0),
        };

        let self_loop_x_delta = if self.inside_self_loop_node_x_delta.is_empty() {
            None
        } else {
            let edge_ref = edge.borrow();
            let src = edge_ref
                .sources_ro()
                .get(0)
                .as_ref()
                .and_then(ElkGraphUtil::connectable_shape_to_node);
            let tgt = edge_ref
                .targets_ro()
                .get(0)
                .as_ref()
                .and_then(ElkGraphUtil::connectable_shape_to_node);
            match (src, tgt) {
                (Some(s), Some(t)) if Rc::ptr_eq(&s, &t) => {
                    let sk = node_key(&s);
                    self.inside_self_loop_node_x_delta
                        .get(&sk)
                        .map(|&delta| (self.resolve_global_xy(&ElkGraphElementRef::Node(s)).0, delta))
                }
                _ => None,
            }
        };

        Ok(EdgeAdjust {
            offset_x,
            offset_y,
            self_loop_x_delta,
        })
    }

    fn compute_edge_adjust(&self, edge: &ElkEdgeRef) -> JsonResult<EdgeAdjust> {
        let ekey = edge_key(edge);
        let containing_node = edge.borrow().containing_node();
        self.compute_edge_adjust_with(edge, ekey, containing_node.as_ref())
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
        self.id_by_element_ref(shape).cloned()
    }

    fn id_by_element_ref(&self, shape: &ElkConnectableShapeRef) -> Option<&JsonId> {
        match shape {
            ElkConnectableShapeRef::Node(node) => self.node_ids_by_key.get(&node_key(node)),
            ElkConnectableShapeRef::Port(port) => self.port_ids_by_key.get(&port_key(port)),
        }
    }

    fn id_by_edge_section(&self, section: &ElkEdgeSectionRef) -> Option<JsonId> {
        self.id_by_edge_section_ref(section).cloned()
    }

    fn id_by_edge_section_ref(&self, section: &ElkEdgeSectionRef) -> Option<&JsonId> {
        self.edge_section_ids_by_key.get(&edge_section_key(section))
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

    fn record_coordinate_modes_from_opts(
        &mut self,
        key: usize,
        shape_opt: Option<ShapeCoords>,
        edge_opt: Option<EdgeCoords>,
        parent: Option<&ElkGraphElementRef>,
    ) {
        let mut shape_mode = shape_opt.unwrap_or(ShapeCoords::Inherit);
        if shape_mode == ShapeCoords::Inherit {
            shape_mode = if self.shape_coords_map.is_empty() {
                ShapeCoords::Parent
            } else {
                parent
                    .map(|p| self.shape_coords_mode(p))
                    .unwrap_or(ShapeCoords::Parent)
            };
        }
        if shape_mode != ShapeCoords::Parent {
            self.shape_coords_map.insert(key, shape_mode);
        }

        let mut edge_mode = edge_opt.unwrap_or(EdgeCoords::Inherit);
        if edge_mode == EdgeCoords::Inherit {
            edge_mode = if self.edge_coords_map.is_empty() {
                EdgeCoords::Container
            } else {
                parent
                    .map(|p| self.edge_coords_mode(p))
                    .unwrap_or(EdgeCoords::Container)
            };
        }
        if edge_mode != EdgeCoords::Container {
            self.edge_coords_map.insert(key, edge_mode);
        }
    }

    fn resolve_global_xy(&self, element: &ElkGraphElementRef) -> (f64, f64) {
        let key = element_key(element);
        {
            let gx_map = self.global_x_map.borrow();
            if let Some(&gx) = gx_map.get(&key) {
                let gy = self.global_y_map.borrow().get(&key).copied().unwrap_or(0.0);
                return (gx, gy);
            }
        }
        let (parent, lx, ly) = match element {
            ElkGraphElementRef::Node(node) => {
                let mut n = node.borrow_mut();
                let p = n.parent().map(ElkGraphElementRef::Node);
                let s = n.connectable().shape();
                (p, s.x(), s.y())
            }
            ElkGraphElementRef::Port(port) => {
                let mut p_mut = port.borrow_mut();
                let p = p_mut.parent().map(ElkGraphElementRef::Node);
                let s = p_mut.connectable().shape();
                (p, s.x(), s.y())
            }
            ElkGraphElementRef::Label(label) => {
                let mut l = label.borrow_mut();
                let p = l.parent();
                let s = l.shape();
                (p, s.x(), s.y())
            }
            ElkGraphElementRef::Edge(_) => return (0.0, 0.0),
        };
        let ancestor = parent.as_ref().and_then(|p| self.shape_ancestor(p));
        let (dx, dy) = ancestor
            .as_ref()
            .map(|a| ensure_sufficient_stack(|| self.resolve_global_xy(a)))
            .unwrap_or((0.0, 0.0));
        let (gx, gy) = (lx + dx, ly + dy);
        self.global_x_map.borrow_mut().insert(key, gx);
        self.global_y_map.borrow_mut().insert(key, gy);
        (gx, gy)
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

    #[inline]
    fn shape_coords_mode(&self, element: &ElkGraphElementRef) -> ShapeCoords {
        if self.shape_coords_map.is_empty() {
            return ShapeCoords::Parent;
        }
        self.shape_coords_map
            .get(&element_key(element))
            .copied()
            .unwrap_or(ShapeCoords::Parent)
    }

    #[inline]
    fn edge_coords_mode(&self, element: &ElkGraphElementRef) -> EdgeCoords {
        self.edge_coords_mode_by_key(element_key(element))
    }

    #[inline]
    fn edge_coords_mode_by_key(&self, key: usize) -> EdgeCoords {
        if self.edge_coords_map.is_empty() {
            return EdgeCoords::Container;
        }
        self.edge_coords_map
            .get(&key)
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

/// Java `jsonObj.idSave` in a message: the id as text, or `null`.
fn id_save_text(json_obj: &Map<String, Value>) -> JsonResult<String> {
    Ok(JsonAdapter::id_save(json_obj)?.unwrap_or_else(|| "null".to_string()))
}

/// A Java `JsonImporter` error about an edge: the message followed by `(edge id: '<id>').`
fn edge_import_error(message: &str, json_edge: &Map<String, Value>) -> JsonImportError {
    let id = match id_save_text(json_edge) {
        Ok(id) => id,
        Err(err) => return err,
    };
    JsonImportError::from(JsonImportException::new(format!(
        "{message} (edge id: '{id}')."
    )))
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
    let num = f64_to_json(value);
    if let Some(slot) = obj.get_mut(key) {
        *slot = num;
    } else {
        obj.insert(key.to_string(), num);
    }
}

/// Java `LayoutOptionData.parseValue` for `elk.direction`: the exact constant name or the
/// ordinal.
pub(crate) fn parse_direction_option(value: &str) -> Option<Direction> {
    const DIRECTIONS: [(&str, Direction); 5] = [
        ("UNDEFINED", Direction::Undefined),
        ("RIGHT", Direction::Right),
        ("LEFT", Direction::Left),
        ("DOWN", Direction::Down),
        ("UP", Direction::Up),
    ];
    let ordinal = java_enum_ordinal(value, DIRECTIONS.iter().map(|(name, _)| *name))?;
    Some(DIRECTIONS[ordinal].1)
}

/// Whether Java parses `value` as `elk.hierarchyHandling` `INCLUDE_CHILDREN`.
pub(crate) fn is_include_children_option(value: &str) -> bool {
    include_children_option(value) == Some(true)
}

/// Whether Java parses `value` as `elk.hierarchyHandling` `INCLUDE_CHILDREN`, or `None` when
/// Java does not parse it (the element then keeps the value of an earlier key).
pub(crate) fn include_children_option(value: &str) -> Option<bool> {
    java_enum_ordinal(value, ["INHERIT", "INCLUDE_CHILDREN", "SEPARATE_CHILDREN"])
        .map(|ordinal| ordinal == 1)
}

/// Whether Java parses `value` as `elk.nodeSize.constraints` with both `PORTS` and
/// `PORT_LABELS`.
pub(crate) fn size_constraints_have_ports_and_port_labels(value: &str) -> bool {
    java_enum_set_ordinals(
        value,
        ["PORTS", "PORT_LABELS", "NODE_LABELS", "MINIMUM_SIZE"],
    )
    .is_some_and(|ordinals| ordinals.contains(&0) && ordinals.contains(&1))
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

pub(crate) fn serde_json_map_is_sorted() -> bool {
    static IS_SORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *IS_SORTED.get_or_init(|| {
        let mut probe = Map::new();
        probe.insert("b".to_string(), Value::Null);
        probe.insert("a".to_string(), Value::Null);
        probe.keys().next().map(String::as_str) == Some("a")
    })
}

struct StreamIndex {
    root_children: Vec<Option<ElkNodeRef>>,
    root_edges: Vec<Option<ElkEdgeRef>>,
    nodes: FxHashMap<JsonPath, ElkNodeRef>,
    ports: FxHashMap<JsonPath, ElkPortRef>,
    edges: FxHashMap<JsonPath, ElkEdgeRef>,
    labels: FxHashMap<JsonPath, ElkLabelRef>,
}

fn write_label_object(label: &ElkLabelRef, json_obj: &Map<String, Value>, out: &mut Vec<u8>) {
    let (x, y, w, h) = {
        let mut l = label.borrow_mut();
        let s = l.shape();
        (s.x(), s.y(), s.width(), s.height())
    };
    let injected: [(&str, f64); 4] = [("height", h), ("width", w), ("x", x), ("y", y)];
    let mut inj_idx = 0usize;
    let mut first = true;
    out.push(b'{');
    for (k, v) in json_obj {
        while inj_idx < 4 && injected[inj_idx].0 < k.as_str() {
            if !first {
                out.push(b',');
            }
            first = false;
            write_json_str(out, injected[inj_idx].0);
            out.push(b':');
            write_json_f64(out, injected[inj_idx].1);
            inj_idx += 1;
        }
        if !first {
            out.push(b',');
        }
        first = false;
        if inj_idx < 4 && injected[inj_idx].0 == k.as_str() {
            write_json_str(out, injected[inj_idx].0);
            out.push(b':');
            write_json_f64(out, injected[inj_idx].1);
            inj_idx += 1;
            continue;
        }
        write_json_str(out, k);
        out.push(b':');
        write_json_value(out, v);
    }
    while inj_idx < 4 {
        if !first {
            out.push(b',');
        }
        first = false;
        write_json_str(out, injected[inj_idx].0);
        out.push(b':');
        write_json_f64(out, injected[inj_idx].1);
        inj_idx += 1;
    }
    out.push(b'}');
}

#[inline]
pub(crate) fn write_u64(out: &mut Vec<u8>, mut v: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    out.extend_from_slice(&buf[i..]);
}

#[inline]
pub(crate) fn write_i64(out: &mut Vec<u8>, v: i64) {
    if v < 0 {
        out.push(b'-');
    }
    write_u64(out, v.unsigned_abs());
}

/// 2^53: every whole `f64` of a smaller magnitude has exactly the digits of the integer, which
/// is what JavaScript writes for it.
const SAFE_INTEGER_LIMIT: f64 = 9_007_199_254_740_992.0;

/// Writes `value` as `JSON.stringify` writes a JavaScript number, so that the output has the
/// text that elkjs gives: `null` for a value that is not finite, `0` for `-0`, and otherwise
/// the shortest digits that read back as the same `f64` (the digits that Java writes too),
/// without an exponent from `1e-6` to below `1e21`.
#[inline]
pub(crate) fn write_json_f64(out: &mut Vec<u8>, value: f64) {
    if !value.is_finite() {
        out.extend_from_slice(b"null");
    } else if value == value.trunc() && value.abs() <= SAFE_INTEGER_LIMIT {
        write_i64(out, value as i64);
    } else {
        let mut text = [0u8; JS_NUMBER_CAPACITY];
        let len = format_js_number(value, &mut text);
        out.extend_from_slice(&text[..len]);
    }
}

/// Enough for a sign, 17 digits, 20 zeros of padding and a point, or for the exponent form.
const JS_NUMBER_CAPACITY: usize = 48;

/// The text of JavaScript `Number.prototype.toString` for a finite `value` other than `-0`.
fn format_js_number(value: f64, text: &mut [u8; JS_NUMBER_CAPACITY]) -> usize {
    let mut buffer = zmij::Buffer::new();
    let shortest = buffer.format_finite(value).as_bytes();
    let (negative, shortest) = match shortest.split_first() {
        Some((b'-', rest)) => (true, rest),
        _ => (false, shortest),
    };
    let (mantissa, exponent) = match shortest.iter().position(|&byte| byte == b'e') {
        Some(index) => {
            let exponent = std::str::from_utf8(&shortest[index + 1..])
                .ok()
                .and_then(|exponent| exponent.trim_start_matches('+').parse::<i32>().ok())
                .unwrap_or(0);
            (&shortest[..index], exponent)
        }
        None => (shortest, 0),
    };

    // The digits without the point, and `point`: the position of the decimal point counted
    // from the first significant digit (JavaScript's `n`).
    let mut digits = [0u8; JS_NUMBER_CAPACITY];
    let mut count = 0;
    let mut integer_digits = None;
    for &byte in mantissa {
        if byte == b'.' {
            integer_digits = Some(count);
        } else if count < digits.len() {
            digits[count] = byte;
            count += 1;
        }
    }
    let mut point = integer_digits.unwrap_or(count) as i32 + exponent;
    let mut first = 0;
    while first + 1 < count && digits[first] == b'0' {
        first += 1;
        point -= 1;
    }
    let mut last = count;
    while last > first + 1 && digits[last - 1] == b'0' {
        last -= 1;
    }
    let digits = &digits[first..last];
    let k = digits.len() as i32;

    let mut len = 0;
    let mut push = |byte: u8| {
        text[len] = byte;
        len += 1;
    };
    if negative {
        push(b'-');
    }
    if k <= point && point <= 21 {
        digits.iter().for_each(|&digit| push(digit));
        (0..point - k).for_each(|_| push(b'0'));
    } else if 0 < point && point <= 21 {
        let (integer, fraction) = digits.split_at(point as usize);
        integer.iter().for_each(|&digit| push(digit));
        push(b'.');
        fraction.iter().for_each(|&digit| push(digit));
    } else if -6 < point && point <= 0 {
        push(b'0');
        push(b'.');
        (0..-point).for_each(|_| push(b'0'));
        digits.iter().for_each(|&digit| push(digit));
    } else {
        push(digits[0]);
        if k > 1 {
            push(b'.');
            digits[1..].iter().for_each(|&digit| push(digit));
        }
        push(b'e');
        let exponent = point - 1;
        push(if exponent < 0 { b'-' } else { b'+' });
        let (exponent_digits, first_digit) = itoa_buffer(exponent.unsigned_abs());
        exponent_digits[first_digit..]
            .iter()
            .for_each(|&digit| push(digit));
    }
    len
}

/// The decimal digits of `value`, right-aligned, with the index of the first one.
fn itoa_buffer(mut value: u32) -> ([u8; 10], usize) {
    let mut buffer = [0u8; 10];
    let mut index = buffer.len();
    loop {
        index -= 1;
        buffer[index] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            return (buffer, index);
        }
    }
}

/// A `serde_json` formatter that writes the numbers of a `Value` like [`write_json_f64`].
pub(crate) struct JsNumberFormatter;

impl serde_json::ser::Formatter for JsNumberFormatter {
    fn write_f64<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        value: f64,
    ) -> std::io::Result<()> {
        let mut out = [0u8; JS_NUMBER_CAPACITY];
        if !value.is_finite() {
            writer.write_all(b"null")
        } else if value == value.trunc() && value.abs() <= SAFE_INTEGER_LIMIT {
            write!(writer, "{}", value as i64)
        } else {
            let len = format_js_number(value, &mut out);
            writer.write_all(&out[..len])
        }
    }
}

/// Writes `value` with the numbers of [`write_json_f64`].
pub(crate) fn write_json_value_js<W: std::io::Write>(
    writer: W,
    value: &Value,
) -> serde_json::Result<()> {
    use serde::Serialize;
    value.serialize(&mut serde_json::Serializer::with_formatter(
        writer,
        JsNumberFormatter,
    ))
}

#[inline]
pub(crate) fn write_json_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    if bytes.iter().all(|&b| b >= 0x20 && b != b'"' && b != b'\\') {
        out.push(b'"');
        out.extend_from_slice(bytes);
        out.push(b'"');
    } else {
        let _ = serde_json::to_writer(&mut *out, s);
    }
}

#[inline]
fn write_json_id(out: &mut Vec<u8>, id: &JsonId) {
    match id {
        JsonId::String(s) => write_json_str(out, s),
        JsonId::Int(i) => write_i64(out, *i),
    }
}

#[inline]
pub(crate) fn write_point(out: &mut Vec<u8>, x: f64, y: f64) {
    out.extend_from_slice(b"{\"x\":");
    write_json_f64(out, x);
    out.extend_from_slice(b",\"y\":");
    write_json_f64(out, y);
    out.push(b'}');
}

fn write_json_value(out: &mut Vec<u8>, v: &Value) {
    match v {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::String(s) => write_json_str(out, s),
        Value::Array(arr) => {
            out.push(b'[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                ensure_sufficient_stack(|| write_json_value(out, item));
            }
            out.push(b']');
        }
        Value::Number(_) | Value::Object(_) => {
            let _ = write_json_value_js(&mut *out, v);
        }
    }
}

fn json_object_ref<'a>(
    root: &'a Value,
    path: &JsonPath,
) -> JsonResult<&'a Map<String, Value>> {
    let value = match path {
        JsonPath::Root => Some(root),
        JsonPath::One(a) => step_value(root, *a),
        JsonPath::Two(a, b) => step_value(root, *a).and_then(|v| step_value(v, *b)),
        JsonPath::Many(steps) => steps
            .iter()
            .try_fold(root, |cur, &step| step_value(cur, step)),
    }
    .ok_or_else(|| {
        JsonImportError::from(JsonImportException::new("JSON pointer did not resolve."))
    })?;
    value
        .as_object()
        .ok_or_else(|| JsonImportError::from(JsonImportException::new("Expected JSON object.")))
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
    obj.insert("x".to_string(), f64_to_json(x));
    obj.insert("y".to_string(), f64_to_json(y));
    Value::Object(obj)
}

fn json_id_value(id: &JsonId) -> Value {
    match id {
        JsonId::String(text) => Value::String(text.clone()),
        JsonId::Int(value) => Value::Number((*value).into()),
    }
}

/// `value` as a JSON value: `null` if it is not finite (see `write_json_f64`).
fn f64_to_json(value: f64) -> Value {
    if value.is_finite() && value == value.trunc() && value.abs() <= SAFE_INTEGER_LIMIT {
        return Value::Number(serde_json::Number::from(value as i64));
    }
    serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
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

pub(crate) fn resolve_property_optional<T: Clone + Send + Sync + 'static>(
    props: &MapPropertyHolder,
    property: &Property<T>,
) -> Option<T> {
    props.get_value(property.id()).and_then(|value| match value {
        PropertyValue::Proxy(proxy) => resolve_proxy::<T>(proxy.as_ref(), property.id()),
        other => other.downcast_ref::<T>().cloned(),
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

#[cfg(test)]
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

#[cfg(test)]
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

fn node_ports(node: &ElkNodeRef) -> Vec<ElkPortRef> {
    node.borrow_mut().ports().iter().cloned().collect()
}

/// Whether Java parses `value` as the boolean option value `true`.
pub(crate) fn is_true_option(value: &str) -> bool {
    java_equals_ignore_case_ascii(value, "true")
}

/// Java `LayoutOptionData.parseValue` for a boolean option.
fn parse_bool_layout_option(value: &Value) -> Option<bool> {
    if let Some(boolean) = value.as_bool() {
        return Some(boolean);
    }
    value.as_str().and_then(|text| {
        if java_equals_ignore_case_ascii(text, "true") {
            Some(true)
        } else if java_equals_ignore_case_ascii(text, "false") {
            Some(false)
        } else {
            None
        }
    })
}

/// Java `LayoutOptionData.parseValue` for `elk.portConstraints`: the exact constant name or the
/// ordinal.
fn parse_port_constraints_layout_option(value: &Value) -> Option<PortConstraints> {
    const PORT_CONSTRAINTS: [(&str, PortConstraints); 6] = [
        ("UNDEFINED", PortConstraints::Undefined),
        ("FREE", PortConstraints::Free),
        ("FIXED_SIDE", PortConstraints::FixedSide),
        ("FIXED_ORDER", PortConstraints::FixedOrder),
        ("FIXED_RATIO", PortConstraints::FixedRatio),
        ("FIXED_POS", PortConstraints::FixedPos),
    ];
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(_) => JsonAdapter::string_val(value).ok()?,
        _ => return None,
    };
    let ordinal = java_enum_ordinal(&text, PORT_CONSTRAINTS.iter().map(|(name, _)| *name))?;
    Some(PORT_CONSTRAINTS[ordinal].1)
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
        assert!(invalid.is_empty());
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

#[cfg(test)]
mod number_text_tests {
    use super::{write_json_f64, write_json_value_js};

    /// `JSON.stringify` of each value in Node.js.
    const CASES: &[(f64, &str)] = &[
        (f64::NAN, "null"),
        (f64::INFINITY, "null"),
        (f64::NEG_INFINITY, "null"),
        (-0.0, "0"),
        (0.0, "0"),
        (1.0, "1"),
        (-1.0, "-1"),
        (0.5, "0.5"),
        (91.99999999999999, "91.99999999999999"),
        (0.30000000000000004, "0.30000000000000004"),
        (12.000000000000002, "12.000000000000002"),
        (9_007_199_254_740_992.0, "9007199254740992"),
        (9_007_199_254_740_994.0, "9007199254740994"),
        (1.152921504606847e18, "1152921504606847000"),
        (-9.223372036854776e18, "-9223372036854776000"),
        (1.8446744073709552e19, "18446744073709552000"),
        (1.2345678901234568e20, "123456789012345680000"),
        (1e21, "1e+21"),
        (-1e21, "-1e+21"),
        (1.5e300, "1.5e+300"),
        (1.7976931348623157e308, "1.7976931348623157e+308"),
        (1e-6, "0.000001"),
        (-1.234e-6, "-0.000001234"),
        (1e-7, "1e-7"),
        (1.5e-7, "1.5e-7"),
        (5e-324, "5e-324"),
    ];

    #[test]
    fn numbers_have_the_text_of_elkjs() {
        for &(value, expected) in CASES {
            let mut out = Vec::new();
            write_json_f64(&mut out, value);
            assert_eq!(String::from_utf8(out).unwrap(), expected, "{value:e}");

            // The DOM output path writes the numbers of a `Value` the same way.
            let json = match serde_json::Number::from_f64(value) {
                Some(number) => serde_json::Value::Number(number),
                None => serde_json::Value::Null,
            };
            let mut out = Vec::new();
            write_json_value_js(&mut out, &json).unwrap();
            assert_eq!(
                String::from_utf8(out).unwrap(),
                expected,
                "{value:e} (value)"
            );
        }
    }
}
