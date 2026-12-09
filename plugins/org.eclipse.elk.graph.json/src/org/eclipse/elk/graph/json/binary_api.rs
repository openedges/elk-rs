//! Compact binary graph protocol for zero-DOM JS ↔ Rust layout transfer.
//!
//! Eliminates `JSON.stringify` → `serde_json::Value` DOM → JSON streaming → `JSON.parse`
//! across NAPI and WASM boundaries while guaranteeing 100% parity with `layout_json`
//! (rare coordinate-mode overrides, self-loop/passthrough post-compactions, and custom
//! section topologies return `STATUS_FALLBACK_JSON` so the JS caller transparently falls
//! back to `layout_json`).

use std::rc::Rc;

use rustc_hash::FxHashMap;

use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::elk_layered::ElkLayered;
use org_eclipse_elk_core::org::eclipse::elk::core::data::{
    LayoutMetaDataService, LayoutOptionData, LayoutOptionType,
};
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::{
    PrivateGraphLayout, RecursiveGraphLayoutEngine,
};
use org_eclipse_elk_core::org::eclipse::elk::core::util::elk_trace::ElkTrace;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::{
    MapPropertyHolder, PropertyId, PropertyValue,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{
    ElkConnectableShapeRef, ElkEdge, ElkEdgeRef, ElkGraphElementRef, ElkLabelRef, ElkNodeRef,
    ElkPortRef, ElkShape,
};

use super::json_importer::{
    include_children_option, is_true_option, parse_direction_option, resolve_property_optional,
    size_constraints_have_ports_and_port_labels,
};
use super::layout_api::{catch_layout, ensure_initialized};

pub const MAGIC: u32 = 0x454C_4B42; // "ELKB"
pub const VERSION: u32 = 1;

pub const STATUS_OK: u32 = 1;
pub const STATUS_FALLBACK_JSON: u32 = 2;

const HEADER_BYTES: usize = 40;
const NODE_RECORD_BYTES: usize = 56;
const PORT_RECORD_BYTES: usize = 56;
const EDGE_RECORD_BYTES: usize = 36;
const LABEL_RECORD_BYTES: usize = 64;
const OPTION_RECORD_BYTES: usize = 16;

const FLAG_HAS_X: u32 = 1 << 0;
const FLAG_HAS_Y: u32 = 1 << 1;
const FLAG_HAS_W: u32 = 1 << 2;
const FLAG_HAS_H: u32 = 1 << 3;

const NONE_U32: u32 = u32::MAX;

#[inline]
fn read_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
fn read_f64(buf: &[u8], off: usize) -> f64 {
    f64::from_le_bytes([
        buf[off],
        buf[off + 1],
        buf[off + 2],
        buf[off + 3],
        buf[off + 4],
        buf[off + 5],
        buf[off + 6],
        buf[off + 7],
    ])
}

#[inline]
fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_f64(out: &mut Vec<u8>, v: f64) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// Match `json_importer::write_json_f64` so binary output values equal
/// `JSON.parse(layout_json(...))`: a value that is not finite becomes NaN, which
/// `binary-codec.js` reads as `null`, and `-0.0` becomes `0`.
#[inline]
fn normalize_output_f64(value: f64) -> f64 {
    if !value.is_finite() {
        return f64::NAN;
    }
    // `write_json_f64` writes `-0.0` as `0`.
    if value == 0.0 {
        0.0
    } else {
        value
    }
}

#[inline]
fn double_value_valid(value: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

#[inline]
fn write_fallback(out: &mut Vec<u8>) {
    out.clear();
    push_u32(out, STATUS_FALLBACK_JSON);
}

struct ParsedHeader<'a> {
    node_count: usize,
    port_count: usize,
    edge_count: usize,
    label_count: usize,
    endpoint_count: usize,
    option_count: usize,
    nodes_off: usize,
    ports_off: usize,
    edges_off: usize,
    endpoints_off: usize,
    labels_off: usize,
    options_off: usize,
    str_table: &'a str,
}

impl<'a> ParsedHeader<'a> {
    fn parse(input: &'a [u8]) -> Result<Self, String> {
        if input.len() < HEADER_BYTES {
            return Err("Invalid binary graph payload: truncated header.".to_string());
        }
        let magic = read_u32(input, 0);
        let version = read_u32(input, 4);
        if magic != MAGIC || version != VERSION {
            return Err(format!(
                "Invalid binary graph header: magic=0x{magic:08x}, version={version}."
            ));
        }
        let node_count = read_u32(input, 8) as usize;
        let port_count = read_u32(input, 12) as usize;
        let edge_count = read_u32(input, 16) as usize;
        let label_count = read_u32(input, 20) as usize;
        let endpoint_count = read_u32(input, 24) as usize;
        let option_count = read_u32(input, 28) as usize;
        let str_table_off = read_u32(input, 32) as usize;
        let str_table_len = read_u32(input, 36) as usize;

        if node_count == 0 {
            return Err("Invalid binary graph payload: missing root node.".to_string());
        }
        let nodes_off = HEADER_BYTES;
        let nodes_bytes = node_count
            .checked_mul(NODE_RECORD_BYTES)
            .ok_or_else(|| "Invalid binary graph payload: node table overflow.".to_string())?;
        let ports_off = nodes_off
            .checked_add(nodes_bytes)
            .ok_or_else(|| "Invalid binary graph payload: offset overflow.".to_string())?;
        let ports_bytes = port_count
            .checked_mul(PORT_RECORD_BYTES)
            .ok_or_else(|| "Invalid binary graph payload: port table overflow.".to_string())?;
        let edges_off = ports_off
            .checked_add(ports_bytes)
            .ok_or_else(|| "Invalid binary graph payload: offset overflow.".to_string())?;
        let edges_bytes = edge_count
            .checked_mul(EDGE_RECORD_BYTES)
            .ok_or_else(|| "Invalid binary graph payload: edge table overflow.".to_string())?;
        let endpoints_off = edges_off
            .checked_add(edges_bytes)
            .ok_or_else(|| "Invalid binary graph payload: offset overflow.".to_string())?;
        let endpoints_bytes = endpoint_count
            .checked_mul(4)
            .ok_or_else(|| "Invalid binary graph payload: endpoint table overflow.".to_string())?;
        let labels_off = endpoints_off
            .checked_add(endpoints_bytes)
            .ok_or_else(|| "Invalid binary graph payload: offset overflow.".to_string())?;
        let labels_bytes = label_count
            .checked_mul(LABEL_RECORD_BYTES)
            .ok_or_else(|| "Invalid binary graph payload: label table overflow.".to_string())?;
        let options_off = labels_off
            .checked_add(labels_bytes)
            .ok_or_else(|| "Invalid binary graph payload: offset overflow.".to_string())?;
        let options_bytes = option_count
            .checked_mul(OPTION_RECORD_BYTES)
            .ok_or_else(|| "Invalid binary graph payload: option table overflow.".to_string())?;
        let options_end = options_off
            .checked_add(options_bytes)
            .ok_or_else(|| "Invalid binary graph payload: offset overflow.".to_string())?;

        let str_end = str_table_off
            .checked_add(str_table_len)
            .ok_or_else(|| "Invalid binary graph payload: string table overflow.".to_string())?;
        if str_table_off < options_end || str_end > input.len() {
            return Err("Invalid binary graph payload: truncated body or string table.".to_string());
        }

        let str_table = std::str::from_utf8(&input[str_table_off..str_end])
            .map_err(|e| format!("Invalid UTF-8 in binary graph string table: {e}"))?;

        Ok(Self {
            node_count,
            port_count,
            edge_count,
            label_count,
            endpoint_count,
            option_count,
            nodes_off,
            ports_off,
            edges_off,
            endpoints_off,
            labels_off,
            options_off,
            str_table,
        })
    }

    #[inline]
    fn get_str(&self, off: u32, len: u32) -> Result<&'a str, String> {
        let start = off as usize;
        let end = start
            .checked_add(len as usize)
            .ok_or_else(|| "Invalid binary graph string range.".to_string())?;
        self.str_table
            .get(start..end)
            .ok_or_else(|| "Invalid binary graph string offset/UTF-8 boundary.".to_string())
    }
}

struct CachedBinaryOption<'a> {
    metadata: Option<LayoutOptionData>,
    scalars: FxHashMap<&'a str, Option<PropertyValue>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OptionScope {
    RootNode,
    ChildNode,
    Edge,
    Other,
}

struct BinaryOptionSetter<'a> {
    cache: FxHashMap<&'a str, CachedBinaryOption<'a>>,
    needs_fallback: bool,
    include_children_hint: bool,
}

impl<'a> BinaryOptionSetter<'a> {
    fn new() -> Self {
        Self {
            cache: FxHashMap::default(),
            needs_fallback: false,
            include_children_hint: false,
        }
    }

    fn apply_range(
        &mut self,
        input: &'a [u8],
        hdr: &ParsedHeader<'a>,
        opt_start: u32,
        opt_count: u32,
        scope: OptionScope,
        properties: &mut MapPropertyHolder,
    ) -> Result<(), String> {
        if opt_count == 0 {
            return Ok(());
        }
        let start = opt_start as usize;
        let end = start
            .checked_add(opt_count as usize)
            .ok_or_else(|| "Invalid binary option range.".to_string())?;
        if end > hdr.option_count {
            return Err("Binary option range out of bounds.".to_string());
        }
        for idx in start..end {
            let rec_off = hdr.options_off + idx * OPTION_RECORD_BYTES;
            let key = hdr.get_str(read_u32(input, rec_off), read_u32(input, rec_off + 4))?;
            let val = hdr.get_str(read_u32(input, rec_off + 8), read_u32(input, rec_off + 12))?;

            self.set_option(properties, scope, key, val);
            if self.needs_fallback {
                return Ok(());
            }
        }
        Ok(())
    }

    fn set_option(
        &mut self,
        properties: &mut MapPropertyHolder,
        scope: OptionScope,
        id: &'a str,
        value: &'a str,
    ) {
        if id == CoreOptions::DIRECTION.id() {
            if let Some(direction) = parse_direction_option(value) {
                properties.set_property(CoreOptions::DIRECTION, Some(direction));
                return;
            }
        }

        let cached = self.cache.entry(id).or_insert_with(|| CachedBinaryOption {
            metadata: LayoutMetaDataService::get_instance().get_option_data_by_suffix(id),
            scalars: FxHashMap::default(),
        });

        if let Some(option_data) = &cached.metadata {
            let canonical_id = option_data.id();
            if canonical_id == CoreOptions::JSON_SHAPE_COORDS.id()
                || canonical_id == CoreOptions::JSON_EDGE_COORDS.id()
            {
                self.needs_fallback = true;
                return;
            }
            if scope == OptionScope::RootNode
                && canonical_id == CoreOptions::HIERARCHY_HANDLING.id()
            {
                // A value that does not parse leaves the value of an earlier key.
                if let Some(include_children) = include_children_option(value) {
                    self.include_children_hint = include_children;
                }
            }
            if matches!(scope, OptionScope::RootNode | OptionScope::ChildNode) {
                if canonical_id == CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE.id()
                    && is_true_option(value)
                {
                    self.needs_fallback = true;
                    return;
                }
                if canonical_id == CoreOptions::NODE_SIZE_CONSTRAINTS.id()
                    && size_constraints_have_ports_and_port_labels(value)
                {
                    self.needs_fallback = true;
                    return;
                }
            }
            if scope == OptionScope::Edge
                && canonical_id == CoreOptions::INSIDE_SELF_LOOPS_YO.id()
                && is_true_option(value)
            {
                self.needs_fallback = true;
                return;
            }
            let parsed = if matches!(
                option_data.option_type(),
                LayoutOptionType::Boolean
                    | LayoutOptionType::Int
                    | LayoutOptionType::String
                    | LayoutOptionType::Double
                    | LayoutOptionType::Enum
                    | LayoutOptionType::EnumSet
            ) {
                if let Some(parsed) = cached.scalars.get(value) {
                    parsed.clone()
                } else {
                    let parsed = option_data.parse_property_value(value);
                    cached.scalars.insert(value, parsed.clone());
                    parsed
                }
            } else {
                option_data.parse_property_value(value)
            };
            if let Some(parsed) = parsed {
                properties.set_property_value(PropertyId::owned(canonical_id), parsed);
            }
        }
    }
}

#[inline]
fn apply_shape_layout(shape: &mut ElkShape, flags: u32, x: f64, y: f64, w: f64, h: f64) {
    if (flags & FLAG_HAS_X) != 0 {
        shape.set_x(double_value_valid(x));
    }
    if (flags & FLAG_HAS_Y) != 0 {
        shape.set_y(double_value_valid(y));
    }
    if (flags & FLAG_HAS_W) != 0 {
        shape.set_width(double_value_valid(w));
    }
    if (flags & FLAG_HAS_H) != 0 {
        shape.set_height(double_value_valid(h));
    }
}

struct ImportedBinaryGraph {
    nodes: Vec<ElkNodeRef>,
    ports: Vec<ElkPortRef>,
    edges: Vec<ElkEdgeRef>,
    labels: Vec<ElkLabelRef>,
    /// `(orig_container_idx, first_src_tagged, first_tgt_tagged)` per edge for O(1) lookup.
    edge_meta: Vec<(u32, u32, u32)>,
    include_children_hint: bool,
    needs_fallback: bool,
}

fn import_binary_graph<'a>(
    input: &'a [u8],
    hdr: &ParsedHeader<'a>,
) -> Result<ImportedBinaryGraph, String> {
    let mut setter = BinaryOptionSetter::new();
    let mut nodes: Vec<ElkNodeRef> = Vec::with_capacity(hdr.node_count);
    let mut node_parent_idx: Vec<u32> = Vec::with_capacity(hdr.node_count);
    let mut ports: Vec<ElkPortRef> = Vec::with_capacity(hdr.port_count);
    let mut port_owner_idx: Vec<u32> = Vec::with_capacity(hdr.port_count);
    let mut edges: Vec<ElkEdgeRef> = Vec::with_capacity(hdr.edge_count);
    let mut labels: Vec<ElkLabelRef> = Vec::with_capacity(hdr.label_count);
    let mut edge_meta: Vec<(u32, u32, u32)> = Vec::with_capacity(hdr.edge_count);

    // 1. Create nodes (topological DFS pre-order: parent_idx < i).
    for i in 0..hdr.node_count {
        let off = hdr.nodes_off + i * NODE_RECORD_BYTES;
        let parent_idx = read_u32(input, off);
        let id = hdr.get_str(read_u32(input, off + 4), read_u32(input, off + 8))?;
        let flags = read_u32(input, off + 12);
        let opt_start = read_u32(input, off + 16);
        let opt_count = read_u32(input, off + 20);
        let x = read_f64(input, off + 24);
        let y = read_f64(input, off + 32);
        let w = read_f64(input, off + 40);
        let h = read_f64(input, off + 48);

        let parent = if i == 0 {
            if parent_idx != NONE_U32 {
                return Err("Binary root node must have parent_idx == u32::MAX.".to_string());
            }
            None
        } else {
            let pidx = parent_idx as usize;
            if pidx >= i {
                return Err("Binary node parent_idx out of topological order.".to_string());
            }
            Some(nodes[pidx].clone())
        };

        let node = ElkGraphUtil::create_node(parent);
        {
            let mut node_mut = node.borrow_mut();
            let shape = node_mut.connectable().shape();
            shape.graph_element().set_identifier(Some(id.to_owned()));
            if opt_count > 0 {
                setter.apply_range(
                    input,
                    hdr,
                    opt_start,
                    opt_count,
                    if i == 0 {
                        OptionScope::RootNode
                    } else {
                        OptionScope::ChildNode
                    },
                    shape.graph_element().properties_mut(),
                )?;
                if setter.needs_fallback {
                    return Ok(ImportedBinaryGraph {
                        nodes: Vec::new(),
                        ports: Vec::new(),
                        edges: Vec::new(),
                        labels: Vec::new(),
                        edge_meta: Vec::new(),
                        include_children_hint: setter.include_children_hint,
                        needs_fallback: true,
                    });
                }
            }
            apply_shape_layout(shape, flags, x, y, w, h);
        }
        nodes.push(node);
        node_parent_idx.push(parent_idx);
    }

    // 2. Create ports.
    for i in 0..hdr.port_count {
        let off = hdr.ports_off + i * PORT_RECORD_BYTES;
        let owner_idx = read_u32(input, off) as usize;
        if owner_idx >= nodes.len() {
            return Err("Binary port owner_node_idx out of bounds.".to_string());
        }
        let id = hdr.get_str(read_u32(input, off + 4), read_u32(input, off + 8))?;
        let flags = read_u32(input, off + 12);
        let opt_start = read_u32(input, off + 16);
        let opt_count = read_u32(input, off + 20);
        let x = read_f64(input, off + 24);
        let y = read_f64(input, off + 32);
        let w = read_f64(input, off + 40);
        let h = read_f64(input, off + 48);

        let port = ElkGraphUtil::create_port(Some(nodes[owner_idx].clone()));
        {
            let mut port_mut = port.borrow_mut();
            let shape = port_mut.connectable().shape();
            shape.graph_element().set_identifier(Some(id.to_owned()));
            if opt_count > 0 {
                setter.apply_range(
                    input,
                    hdr,
                    opt_start,
                    opt_count,
                    OptionScope::Other,
                    shape.graph_element().properties_mut(),
                )?;
                if setter.needs_fallback {
                    return Ok(ImportedBinaryGraph {
                        nodes: Vec::new(),
                        ports: Vec::new(),
                        edges: Vec::new(),
                        labels: Vec::new(),
                        edge_meta: Vec::new(),
                        include_children_hint: setter.include_children_hint,
                        needs_fallback: true,
                    });
                }
            }
            apply_shape_layout(shape, flags, x, y, w, h);
        }
        ports.push(port);
        port_owner_idx.push(owner_idx as u32);
    }

    // 3. Create edges & update containment (DFS pre-order matching JsonImporter::transform_edges).
    let resolve_endpoint = |tagged: u32| -> Result<ElkConnectableShapeRef, String> {
        let idx = (tagged >> 1) as usize;
        if (tagged & 1) == 0 {
            nodes
                .get(idx)
                .map(|n| ElkConnectableShapeRef::Node(n.clone()))
                .ok_or_else(|| "Binary edge node endpoint out of bounds.".to_string())
        } else {
            ports
                .get(idx)
                .map(|p| ElkConnectableShapeRef::Port(p.clone()))
                .ok_or_else(|| "Binary edge port endpoint out of bounds.".to_string())
        }
    };

    for i in 0..hdr.edge_count {
        let off = hdr.edges_off + i * EDGE_RECORD_BYTES;
        let container_idx_u32 = read_u32(input, off);
        let container_idx = container_idx_u32 as usize;
        if container_idx >= nodes.len() {
            return Err("Binary edge container_node_idx out of bounds.".to_string());
        }
        let id = hdr.get_str(read_u32(input, off + 4), read_u32(input, off + 8))?;
        let src_start = read_u32(input, off + 12) as usize;
        let src_count = read_u32(input, off + 16) as usize;
        let tgt_start = read_u32(input, off + 20) as usize;
        let tgt_count = read_u32(input, off + 24) as usize;
        let opt_start = read_u32(input, off + 28);
        let opt_count = read_u32(input, off + 32);

        if src_count == 0 || tgt_count == 0 {
            return Err(format!(
                "org.eclipse.elk.graph.json.JsonImportException: An edge must have at least one \
                 source and one target (edge id: '{id}')."
            ));
        }
        let src_end = src_start
            .checked_add(src_count)
            .ok_or_else(|| "Binary edge source range overflow.".to_string())?;
        let tgt_end = tgt_start
            .checked_add(tgt_count)
            .ok_or_else(|| "Binary edge target range overflow.".to_string())?;
        if src_end > hdr.endpoint_count || tgt_end > hdr.endpoint_count {
            return Err("Binary edge endpoint range out of bounds.".to_string());
        }

        let edge = ElkGraphUtil::create_edge(Some(nodes[container_idx].clone()));
        edge.borrow_mut().element().set_identifier(Some(id.to_owned()));

        let mut first_src_tagged = NONE_U32;
        for ep_idx in src_start..src_end {
            let tagged = read_u32(input, hdr.endpoints_off + ep_idx * 4);
            if ep_idx == src_start {
                first_src_tagged = tagged;
            }
            ElkEdge::add_source(&edge, resolve_endpoint(tagged)?);
        }
        let mut first_tgt_tagged = NONE_U32;
        for ep_idx in tgt_start..tgt_end {
            let tagged = read_u32(input, hdr.endpoints_off + ep_idx * 4);
            if ep_idx == tgt_start {
                first_tgt_tagged = tagged;
            }
            ElkEdge::add_target(&edge, resolve_endpoint(tagged)?);
        }

        if opt_count > 0 {
            let mut edge_mut = edge.borrow_mut();
            setter.apply_range(
                input,
                hdr,
                opt_start,
                opt_count,
                OptionScope::Edge,
                edge_mut.element().properties_mut(),
            )?;
            if setter.needs_fallback {
                return Ok(ImportedBinaryGraph {
                    nodes: Vec::new(),
                    ports: Vec::new(),
                    edges: Vec::new(),
                    labels: Vec::new(),
                    edge_meta: Vec::new(),
                    include_children_hint: setter.include_children_hint,
                    needs_fallback: true,
                });
            }
        }

        let endpoint_parent = |tagged: u32| -> u32 {
            let idx = (tagged >> 1) as usize;
            let owner_node = if (tagged & 1) == 0 {
                idx
            } else {
                port_owner_idx[idx] as usize
            };
            node_parent_idx[owner_node]
        };
        if src_count == 1 && tgt_count == 1 {
            let sp = endpoint_parent(first_src_tagged);
            let tp = endpoint_parent(first_tgt_tagged);
            if sp == tp && sp != NONE_U32 {
                if sp != container_idx_u32 {
                    ElkEdge::set_containing_node(&edge, Some(nodes[sp as usize].clone()));
                }
            } else {
                ElkGraphUtil::update_containment(&edge);
            }
        } else {
            ElkGraphUtil::update_containment(&edge);
        }
        edges.push(edge);
        edge_meta.push((container_idx_u32, first_src_tagged, first_tgt_tagged));
    }

    // 4. Create labels on nodes, ports, and edges.
    for i in 0..hdr.label_count {
        let off = hdr.labels_off + i * LABEL_RECORD_BYTES;
        let owner_tagged = read_u32(input, off);
        let owner_kind = owner_tagged & 3;
        let owner_idx = (owner_tagged >> 2) as usize;
        let parent = match owner_kind {
            0 => ElkGraphElementRef::Node(
                nodes
                    .get(owner_idx)
                    .ok_or_else(|| "Binary label node owner out of bounds.".to_string())?
                    .clone(),
            ),
            1 => ElkGraphElementRef::Port(
                ports
                    .get(owner_idx)
                    .ok_or_else(|| "Binary label port owner out of bounds.".to_string())?
                    .clone(),
            ),
            2 => ElkGraphElementRef::Edge(
                edges
                    .get(owner_idx)
                    .ok_or_else(|| "Binary label edge owner out of bounds.".to_string())?
                    .clone(),
            ),
            _ => return Err("Invalid binary label owner kind.".to_string()),
        };

        let id_off = read_u32(input, off + 4);
        let id_len = read_u32(input, off + 8);
        let text_off = read_u32(input, off + 12);
        let text_len = read_u32(input, off + 16);
        let flags = read_u32(input, off + 20);
        let opt_start = read_u32(input, off + 24);
        let opt_count = read_u32(input, off + 28);
        let x = read_f64(input, off + 32);
        let y = read_f64(input, off + 40);
        let w = read_f64(input, off + 48);
        let h = read_f64(input, off + 56);

        let text = if text_len == 0 {
            String::new()
        } else {
            hdr.get_str(text_off, text_len)?.to_owned()
        };
        let label = ElkGraphUtil::create_label_with_text(text, Some(parent));
        {
            let mut label_mut = label.borrow_mut();
            let shape = label_mut.shape();
            if id_len != NONE_U32 {
                let id = hdr.get_str(id_off, id_len)?;
                shape.graph_element().set_identifier(Some(id.to_owned()));
            }
            if opt_count > 0 {
                setter.apply_range(
                    input,
                    hdr,
                    opt_start,
                    opt_count,
                    OptionScope::Other,
                    shape.graph_element().properties_mut(),
                )?;
                if setter.needs_fallback {
                    return Ok(ImportedBinaryGraph {
                        nodes: Vec::new(),
                        ports: Vec::new(),
                        edges: Vec::new(),
                        labels: Vec::new(),
                        edge_meta: Vec::new(),
                        include_children_hint: setter.include_children_hint,
                        needs_fallback: true,
                    });
                }
            }
            apply_shape_layout(shape, flags, x, y, w, h);
        }
        labels.push(label);
    }

    Ok(ImportedBinaryGraph {
        nodes,
        ports,
        edges,
        labels,
        edge_meta,
        include_children_hint: setter.include_children_hint,
        needs_fallback: false,
    })
}

fn has_coord_override(props: &MapPropertyHolder) -> bool {
    !props.is_empty()
        && (resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS).is_some()
            || resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS).is_some())
}

/// Run ELK layout on a binary-encoded graph and return the binary response buffer.
pub fn layout_binary(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    layout_binary_into(input, &mut out)?;
    Ok(out)
}

/// Run ELK layout on a binary-encoded graph, writing the response directly into `out`.
///
/// Reuses `out`'s existing allocation across calls (used by WASM linear-memory I/O).
pub fn layout_binary_into(input: &[u8], out: &mut Vec<u8>) -> Result<(), String> {
    ensure_initialized();
    out.clear();

    if ElkTrace::global().json_edge_adjust {
        write_fallback(out);
        return Ok(());
    }

    catch_layout(|| {
        let hdr = ParsedHeader::parse(input)?;
        let mut graph = import_binary_graph(input, &hdr)?;
        if graph.needs_fallback {
            write_fallback(out);
            return Ok(());
        }

        let mut engine = RecursiveGraphLayoutEngine::new();
        ElkLayered::reset_trace_step_counter();
        if engine.layout_private_graph(&graph.nodes[0]) == PrivateGraphLayout::RetrySequentially {
            drop(graph);
            graph = import_binary_graph(input, &hdr)?;
            if graph.needs_fallback {
                write_fallback(out);
                return Ok(());
            }
            engine.layout(&graph.nodes[0], &mut BasicProgressMonitor::new());
        }

        // Pre-reserve estimated response size to avoid reallocations.
        let est = 4usize
            .saturating_add(
                graph
                    .nodes
                    .len()
                    .saturating_add(graph.ports.len())
                    .saturating_add(graph.labels.len())
                    .saturating_mul(32),
            )
            .saturating_add(graph.edges.len().saturating_mul(72));
        if out.capacity() < est {
            out.reserve(est);
        }
        push_u32(out, STATUS_OK);

        // 1. Write node geometry & verify no post-layout passthrough / coord override.
        for node in &graph.nodes {
            let (x, y, w, h, fallback) = {
                let mut n = node.borrow_mut();
                let has_ports = !n.ports().is_empty();
                let children_len = n.children().len();
                let shape = n.connectable().shape();
                let (x, y, w, h) = (shape.x(), shape.y(), shape.width(), shape.height());
                let props = shape.graph_element().properties();
                let coord_ov = has_coord_override(props);
                let maybe_passthrough = !graph.include_children_hint
                    && has_ports
                    && children_len == 1
                    && (h - 24.0).abs() <= 1e-9
                    && ((w - 24.0).abs() <= 1e-9 || (w - 64.0).abs() <= 1e-9);
                (x, y, w, h, coord_ov || maybe_passthrough)
            };
            if fallback {
                write_fallback(out);
                return Ok(());
            }
            push_f64(out, normalize_output_f64(x));
            push_f64(out, normalize_output_f64(y));
            push_f64(out, normalize_output_f64(w));
            push_f64(out, normalize_output_f64(h));
        }

        // 2. Write port geometry.
        for port in &graph.ports {
            let (x, y, w, h, coord_ov) = {
                let mut p = port.borrow_mut();
                let shape = p.connectable().shape();
                let ov = has_coord_override(shape.graph_element().properties());
                (shape.x(), shape.y(), shape.width(), shape.height(), ov)
            };
            if coord_ov {
                write_fallback(out);
                return Ok(());
            }
            push_f64(out, normalize_output_f64(x));
            push_f64(out, normalize_output_f64(y));
            push_f64(out, normalize_output_f64(w));
            push_f64(out, normalize_output_f64(h));
        }

        // 3. Write label geometry.
        for label in &graph.labels {
            let (x, y, w, h, coord_ov) = {
                let mut l = label.borrow_mut();
                let shape = l.shape();
                let ov = has_coord_override(shape.graph_element().properties());
                (shape.x(), shape.y(), shape.width(), shape.height(), ov)
            };
            if coord_ov {
                write_fallback(out);
                return Ok(());
            }
            push_f64(out, normalize_output_f64(x));
            push_f64(out, normalize_output_f64(y));
            push_f64(out, normalize_output_f64(w));
            push_f64(out, normalize_output_f64(h));
        }

        // 4. Write edges (sections + junctionPoints + container).
        // Lazily populate pointer lookup maps ONLY if an edge moved container or a
        // section references a shape other than the edge's primary source/target.
        let mut node_ptr_to_idx: Option<FxHashMap<usize, u32>> = None;
        let mut shape_ptr_to_tagged: Option<FxHashMap<usize, u32>> = None;

        for (edge_idx, edge) in graph.edges.iter().enumerate() {
            let (orig_container_idx, first_src_tagged, first_tgt_tagged) =
                graph.edge_meta[edge_idx];

            let (sections, junction_points, containing_node, fallback) = {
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
                let (jps, ov) = if props.is_empty() {
                    (None, false)
                } else {
                    let ov = has_coord_override(props)
                        || props
                            .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                            .unwrap_or(false);
                    let jps = if props.has_property(CoreOptions::JUNCTION_POINTS) {
                        props.get_property(CoreOptions::JUNCTION_POINTS)
                    } else {
                        None
                    };
                    (jps, ov)
                };
                (sections, jps, cn, ov)
            };

            if fallback {
                write_fallback(out);
                return Ok(());
            }

            let jp_slice_len = junction_points.as_ref().map_or(0, |jps| jps.len());
            if (!sections.is_empty() || jp_slice_len > 0) && containing_node.is_none() {
                return Err("org.eclipse.elk.graph.json.JsonImportException: Edge has no container."
                    .to_string());
            }

            let container_idx = if let Some(cn) = containing_node.as_ref() {
                if Rc::ptr_eq(cn, &graph.nodes[orig_container_idx as usize]) {
                    orig_container_idx
                } else {
                    let map = node_ptr_to_idx.get_or_insert_with(|| {
                        let mut m = FxHashMap::with_capacity_and_hasher(
                            graph.nodes.len(),
                            Default::default(),
                        );
                        for (idx, n) in graph.nodes.iter().enumerate() {
                            m.insert(Rc::as_ptr(n) as usize, idx as u32);
                        }
                        m
                    });
                    map.get(&(Rc::as_ptr(cn) as usize))
                        .copied()
                        .unwrap_or(NONE_U32)
                }
            } else {
                NONE_U32
            };

            push_u32(out, container_idx);
            push_u32(out, sections.len() as u32);
            push_u32(out, jp_slice_len as u32);

            for section in &sections {
                let mut sec = section.borrow_mut();
                if sec.identifier().is_some()
                    || !sec.incoming_sections().is_empty()
                    || !sec.outgoing_sections().is_empty()
                {
                    drop(sec);
                    write_fallback(out);
                    return Ok(());
                }

                let start_x = sec.start_x();
                let start_y = sec.start_y();
                let end_x = sec.end_x();
                let end_y = sec.end_y();
                let incoming_shape = sec.incoming_shape();
                let outgoing_shape = sec.outgoing_shape();

                push_f64(out, normalize_output_f64(start_x));
                push_f64(out, normalize_output_f64(start_y));
                push_f64(out, normalize_output_f64(end_x));
                push_f64(out, normalize_output_f64(end_y));

                let inc_tagged = resolve_shape_tagged(
                    incoming_shape.as_ref(),
                    first_src_tagged,
                    &graph.nodes,
                    &graph.ports,
                    &mut shape_ptr_to_tagged,
                );
                let out_tagged = resolve_shape_tagged(
                    outgoing_shape.as_ref(),
                    first_tgt_tagged,
                    &graph.nodes,
                    &graph.ports,
                    &mut shape_ptr_to_tagged,
                );
                push_u32(out, inc_tagged);
                push_u32(out, out_tagged);

                let bends = sec.bend_points();
                push_u32(out, bends.len() as u32);
                for bend in bends.iter() {
                    let br = bend.borrow();
                    push_f64(out, normalize_output_f64(br.x()));
                    push_f64(out, normalize_output_f64(br.y()));
                }
            }

            if let Some(jps) = junction_points.as_ref() {
                for jp in jps.iter() {
                    push_f64(out, normalize_output_f64(jp.x));
                    push_f64(out, normalize_output_f64(jp.y));
                }
            }
        }

        Ok(())
    })
}

#[inline]
fn matches_tagged(
    shape: &ElkConnectableShapeRef,
    hint: u32,
    nodes: &[ElkNodeRef],
    ports: &[ElkPortRef],
) -> bool {
    if hint == NONE_U32 {
        return false;
    }
    let idx = (hint >> 1) as usize;
    match (shape, hint & 1) {
        (ElkConnectableShapeRef::Node(n), 0) => nodes.get(idx).is_some_and(|c| Rc::ptr_eq(n, c)),
        (ElkConnectableShapeRef::Port(p), 1) => ports.get(idx).is_some_and(|c| Rc::ptr_eq(p, c)),
        _ => false,
    }
}

#[inline]
fn resolve_shape_tagged(
    shape: Option<&ElkConnectableShapeRef>,
    hint: u32,
    nodes: &[ElkNodeRef],
    ports: &[ElkPortRef],
    cache: &mut Option<FxHashMap<usize, u32>>,
) -> u32 {
    let Some(shape) = shape else {
        return NONE_U32;
    };
    if matches_tagged(shape, hint, nodes, ports) {
        return hint;
    }
    let map = cache.get_or_insert_with(|| {
        let mut m =
            FxHashMap::with_capacity_and_hasher(nodes.len() + ports.len(), Default::default());
        for (idx, n) in nodes.iter().enumerate() {
            m.insert(Rc::as_ptr(n) as usize, (idx as u32) << 1);
        }
        for (idx, p) in ports.iter().enumerate() {
            m.insert(Rc::as_ptr(p) as usize, ((idx as u32) << 1) | 1);
        }
        m
    });
    let key = match shape {
        ElkConnectableShapeRef::Node(n) => Rc::as_ptr(n) as usize,
        ElkConnectableShapeRef::Port(p) => Rc::as_ptr(p) as usize,
    };
    map.get(&key).copied().unwrap_or(NONE_U32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::eclipse::elk::graph::json::layout_api::layout_json;
    use serde_json::{json, Map, Value};

    struct TestShapeRec {
        owner: u32,
        id_off: u32,
        id_len: u32,
        flags: u32,
        opt_start: u32,
        opt_count: u32,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    struct TestEdgeRec {
        container: u32,
        id_off: u32,
        id_len: u32,
        src_start: u32,
        src_count: u32,
        tgt_start: u32,
        tgt_count: u32,
        opt_start: u32,
        opt_count: u32,
    }

    struct TestLabelRec {
        owner: u32,
        id_off: u32,
        id_len: u32,
        text_off: u32,
        text_len: u32,
        flags: u32,
        opt_start: u32,
        opt_count: u32,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    struct TestEncoder {
        nodes: Vec<TestShapeRec>,
        ports: Vec<TestShapeRec>,
        edges: Vec<TestEdgeRec>,
        endpoints: Vec<u32>,
        labels: Vec<TestLabelRec>,
        options: Vec<(u32, u32, u32, u32)>,
        strings: Vec<u8>,
        node_ids: Vec<String>,
        port_ids: Vec<String>,
        id_map: FxHashMap<String, u32>,
    }

    impl TestEncoder {
        fn new() -> Self {
            Self {
                nodes: Vec::new(),
                ports: Vec::new(),
                edges: Vec::new(),
                endpoints: Vec::new(),
                labels: Vec::new(),
                options: Vec::new(),
                strings: Vec::new(),
                node_ids: Vec::new(),
                port_ids: Vec::new(),
                id_map: FxHashMap::default(),
            }
        }

        fn add_str(&mut self, s: &str) -> (u32, u32) {
            let off = self.strings.len() as u32;
            self.strings.extend_from_slice(s.as_bytes());
            (off, s.len() as u32)
        }

        fn encode_opts(&mut self, obj: &Map<String, Value>) -> (u32, u32) {
            let start = self.options.len() as u32;
            if let Some(opts) = obj
                .get("layoutOptions")
                .or_else(|| obj.get("properties"))
                .and_then(Value::as_object)
            {
                for (k, v) in opts {
                    let v_str = match v {
                        Value::String(s) => s.clone(),
                        Value::Number(n) => n.to_string(),
                        Value::Bool(b) => b.to_string(),
                        Value::Null => "null".to_string(),
                        _ => panic!("unexpected non-primitive option"),
                    };
                    let (ko, kl) = self.add_str(k);
                    let (vo, vl) = self.add_str(&v_str);
                    self.options.push((ko, kl, vo, vl));
                }
            }
            (start, self.options.len() as u32 - start)
        }

        fn shape_fields(obj: &Map<String, Value>) -> (u32, f64, f64, f64, f64) {
            let mut flags = 0u32;
            let mut x = 0.0;
            let mut y = 0.0;
            let mut w = 0.0;
            let mut h = 0.0;
            if let Some(v) = obj.get("x").and_then(Value::as_f64) {
                flags |= FLAG_HAS_X;
                x = v;
            }
            if let Some(v) = obj.get("y").and_then(Value::as_f64) {
                flags |= FLAG_HAS_Y;
                y = v;
            }
            if let Some(v) = obj.get("width").and_then(Value::as_f64) {
                flags |= FLAG_HAS_W;
                w = v;
            }
            if let Some(v) = obj.get("height").and_then(Value::as_f64) {
                flags |= FLAG_HAS_H;
                h = v;
            }
            (flags, x, y, w, h)
        }

        fn add_labels(&mut self, obj: &Map<String, Value>, owner_tagged: u32) {
            if let Some(arr) = obj.get("labels").and_then(Value::as_array) {
                for item in arr {
                    let lobj = item.as_object().unwrap();
                    let (io, il) = match lobj.get("id").and_then(Value::as_str) {
                        Some(s) => self.add_str(s),
                        None => (0, NONE_U32),
                    };
                    let (to, tl) = match lobj.get("text").and_then(Value::as_str) {
                        Some(s) => self.add_str(s),
                        None => (0, 0),
                    };
                    let (flags, x, y, w, h) = Self::shape_fields(lobj);
                    let (os, oc) = self.encode_opts(lobj);
                    self.labels.push(TestLabelRec {
                        owner: owner_tagged,
                        id_off: io,
                        id_len: il,
                        text_off: to,
                        text_len: tl,
                        flags,
                        opt_start: os,
                        opt_count: oc,
                        x,
                        y,
                        w,
                        h,
                    });
                }
            }
        }

        fn visit_node(&mut self, obj: &Map<String, Value>, parent_idx: u32) -> u32 {
            let node_idx = self.nodes.len() as u32;
            let id = obj.get("id").and_then(Value::as_str).unwrap();
            let (io, il) = self.add_str(id);
            let (flags, x, y, w, h) = Self::shape_fields(obj);
            let (os, oc) = self.encode_opts(obj);
            self.nodes.push(TestShapeRec {
                owner: parent_idx,
                id_off: io,
                id_len: il,
                flags,
                opt_start: os,
                opt_count: oc,
                x,
                y,
                w,
                h,
            });
            self.node_ids.push(id.to_owned());
            self.id_map.insert(id.to_owned(), node_idx << 1);

            if let Some(ports) = obj.get("ports").and_then(Value::as_array) {
                for p in ports {
                    let pobj = p.as_object().unwrap();
                    let port_idx = self.ports.len() as u32;
                    let pid = pobj.get("id").and_then(Value::as_str).unwrap();
                    let (pio, pil) = self.add_str(pid);
                    let (pf, px, py, pw, ph) = Self::shape_fields(pobj);
                    let (pos, poc) = self.encode_opts(pobj);
                    self.ports.push(TestShapeRec {
                        owner: node_idx,
                        id_off: pio,
                        id_len: pil,
                        flags: pf,
                        opt_start: pos,
                        opt_count: poc,
                        x: px,
                        y: py,
                        w: pw,
                        h: ph,
                    });
                    self.port_ids.push(pid.to_owned());
                    self.id_map.insert(pid.to_owned(), (port_idx << 1) | 1);
                    self.add_labels(pobj, (port_idx << 2) | 1);
                }
            }
            self.add_labels(obj, node_idx << 2);
            if let Some(children) = obj.get("children").and_then(Value::as_array) {
                for c in children {
                    self.visit_node(c.as_object().unwrap(), node_idx);
                }
            }
            node_idx
        }

        fn visit_edges(&mut self, obj: &Map<String, Value>) {
            let id = obj.get("id").and_then(Value::as_str).unwrap();
            let container_idx = self.id_map[id] >> 1;
            if let Some(edges) = obj.get("edges").and_then(Value::as_array) {
                for e in edges {
                    let eobj = e.as_object().unwrap();
                    let edge_idx = self.edges.len() as u32;
                    let eid = eobj.get("id").and_then(Value::as_str).unwrap();
                    let (eio, eil) = self.add_str(eid);
                    let src_start = self.endpoints.len() as u32;
                    for s in eobj.get("sources").and_then(Value::as_array).unwrap() {
                        self.endpoints.push(self.id_map[s.as_str().unwrap()]);
                    }
                    let src_count = self.endpoints.len() as u32 - src_start;
                    let tgt_start = self.endpoints.len() as u32;
                    for t in eobj.get("targets").and_then(Value::as_array).unwrap() {
                        self.endpoints.push(self.id_map[t.as_str().unwrap()]);
                    }
                    let tgt_count = self.endpoints.len() as u32 - tgt_start;
                    let (os, oc) = self.encode_opts(eobj);
                    self.edges.push(TestEdgeRec {
                        container: container_idx,
                        id_off: eio,
                        id_len: eil,
                        src_start,
                        src_count,
                        tgt_start,
                        tgt_count,
                        opt_start: os,
                        opt_count: oc,
                    });
                    self.add_labels(eobj, (edge_idx << 2) | 2);
                }
            }
            if let Some(children) = obj.get("children").and_then(Value::as_array) {
                for c in children {
                    self.visit_edges(c.as_object().unwrap());
                }
            }
        }

        fn encode(graph: &Value) -> (Vec<u8>, Self) {
            let mut enc = Self::new();
            let obj = graph.as_object().unwrap();
            enc.visit_node(obj, NONE_U32);
            enc.visit_edges(obj);

            let str_off = HEADER_BYTES
                + enc.nodes.len() * NODE_RECORD_BYTES
                + enc.ports.len() * PORT_RECORD_BYTES
                + enc.edges.len() * EDGE_RECORD_BYTES
                + enc.endpoints.len() * 4
                + enc.labels.len() * LABEL_RECORD_BYTES
                + enc.options.len() * OPTION_RECORD_BYTES;
            let mut buf = Vec::with_capacity(str_off + enc.strings.len());
            push_u32(&mut buf, MAGIC);
            push_u32(&mut buf, VERSION);
            push_u32(&mut buf, enc.nodes.len() as u32);
            push_u32(&mut buf, enc.ports.len() as u32);
            push_u32(&mut buf, enc.edges.len() as u32);
            push_u32(&mut buf, enc.labels.len() as u32);
            push_u32(&mut buf, enc.endpoints.len() as u32);
            push_u32(&mut buf, enc.options.len() as u32);
            push_u32(&mut buf, str_off as u32);
            push_u32(&mut buf, enc.strings.len() as u32);
            for n in &enc.nodes {
                push_u32(&mut buf, n.owner);
                push_u32(&mut buf, n.id_off);
                push_u32(&mut buf, n.id_len);
                push_u32(&mut buf, n.flags);
                push_u32(&mut buf, n.opt_start);
                push_u32(&mut buf, n.opt_count);
                push_f64(&mut buf, n.x);
                push_f64(&mut buf, n.y);
                push_f64(&mut buf, n.w);
                push_f64(&mut buf, n.h);
            }
            for p in &enc.ports {
                push_u32(&mut buf, p.owner);
                push_u32(&mut buf, p.id_off);
                push_u32(&mut buf, p.id_len);
                push_u32(&mut buf, p.flags);
                push_u32(&mut buf, p.opt_start);
                push_u32(&mut buf, p.opt_count);
                push_f64(&mut buf, p.x);
                push_f64(&mut buf, p.y);
                push_f64(&mut buf, p.w);
                push_f64(&mut buf, p.h);
            }
            for e in &enc.edges {
                push_u32(&mut buf, e.container);
                push_u32(&mut buf, e.id_off);
                push_u32(&mut buf, e.id_len);
                push_u32(&mut buf, e.src_start);
                push_u32(&mut buf, e.src_count);
                push_u32(&mut buf, e.tgt_start);
                push_u32(&mut buf, e.tgt_count);
                push_u32(&mut buf, e.opt_start);
                push_u32(&mut buf, e.opt_count);
            }
            for &ep in &enc.endpoints {
                push_u32(&mut buf, ep);
            }
            for l in &enc.labels {
                push_u32(&mut buf, l.owner);
                push_u32(&mut buf, l.id_off);
                push_u32(&mut buf, l.id_len);
                push_u32(&mut buf, l.text_off);
                push_u32(&mut buf, l.text_len);
                push_u32(&mut buf, l.flags);
                push_u32(&mut buf, l.opt_start);
                push_u32(&mut buf, l.opt_count);
                push_f64(&mut buf, l.x);
                push_f64(&mut buf, l.y);
                push_f64(&mut buf, l.w);
                push_f64(&mut buf, l.h);
            }
            for o in &enc.options {
                push_u32(&mut buf, o.0);
                push_u32(&mut buf, o.1);
                push_u32(&mut buf, o.2);
                push_u32(&mut buf, o.3);
            }
            buf.extend_from_slice(&enc.strings);
            (buf, enc)
        }
    }

    #[test]
    fn binary_matches_layout_json_across_algorithms_ports_labels_and_hierarchy() {
        let graphs = [
            json!({
                "id": "root",
                "layoutOptions": { "elk.algorithm": "layered", "elk.direction": "RIGHT" },
                "children": [
                    {
                        "id": "n1", "width": 40, "height": 30,
                        "ports": [{"id": "p1", "width": 5, "height": 5, "labels": [{"text": "P1", "width": 10, "height": 8}]}],
                        "labels": [{"id": "l1", "text": "N1", "width": 14, "height": 10}]
                    },
                    {
                        "id": "n2", "width": 50, "height": 40,
                        "children": [
                            {"id": "c1", "width": 20, "height": 20},
                            {"id": "c2", "width": 20, "height": 20}
                        ],
                        "edges": [
                            {"id": "ce1", "sources": ["c1"], "targets": ["c2"]}
                        ]
                    }
                ],
                "edges": [
                    {
                        "id": "e1",
                        "sources": ["p1"],
                        "targets": ["n2"],
                        "labels": [{"text": "E1", "width": 12, "height": 8}]
                    }
                ]
            }),
            json!({
                "id": "root",
                "layoutOptions": { "elk.algorithm": "stress" },
                "children": [
                    {"id": "a", "width": 20, "height": 20},
                    {"id": "b", "width": 20, "height": 20},
                    {"id": "c", "width": 20, "height": 20}
                ],
                "edges": [
                    {"id": "e1", "sources": ["a"], "targets": ["b"]},
                    {"id": "e2", "sources": ["b"], "targets": ["c"]}
                ]
            }),
            json!({
                "id": "root",
                "layoutOptions": { "elk.algorithm": "rectpacking" },
                "children": [
                    {"id": "r1", "width": 30, "height": 20},
                    {"id": "r2", "width": 40, "height": 50},
                    {"id": "r3", "width": 15, "height": 25}
                ]
            }),
        ];

        for g in &graphs {
            let expected: Value =
                serde_json::from_str(&layout_json(&g.to_string(), "{}").unwrap()).unwrap();
            let (bin_in, enc) = TestEncoder::encode(g);
            let bin_out = layout_binary(&bin_in).unwrap();
            assert_eq!(read_u32(&bin_out, 0), STATUS_OK);

            // Check root node and first child geometry exactly match JSON output.
            assert_eq!(read_f64(&bin_out, 4), expected["x"].as_f64().unwrap());
            assert_eq!(read_f64(&bin_out, 12), expected["y"].as_f64().unwrap());
            assert_eq!(read_f64(&bin_out, 20), expected["width"].as_f64().unwrap());
            assert_eq!(read_f64(&bin_out, 28), expected["height"].as_f64().unwrap());

            let c0 = &expected["children"][0];
            assert_eq!(read_f64(&bin_out, 36), c0["x"].as_f64().unwrap());
            assert_eq!(read_f64(&bin_out, 44), c0["y"].as_f64().unwrap());
            assert_eq!(read_f64(&bin_out, 52), c0["width"].as_f64().unwrap());
            assert_eq!(read_f64(&bin_out, 60), c0["height"].as_f64().unwrap());
            assert_eq!(enc.nodes.len(), if g["children"][1].get("children").is_some() { 5 } else { 4 });
        }
    }

    #[test]
    fn binary_returns_fallback_status_on_coord_overrides() {
        let g = json!({
            "id": "root",
            "layoutOptions": { "org.eclipse.elk.json.shapeCoords": "ROOT" },
            "children": [{"id": "n1", "width": 20, "height": 20}]
        });
        let (bin_in, _) = TestEncoder::encode(&g);
        let bin_out = layout_binary(&bin_in).unwrap();
        assert_eq!(bin_out.len(), 4);
        assert_eq!(read_u32(&bin_out, 0), STATUS_FALLBACK_JSON);
    }

    #[test]
    fn binary_rejects_truncated_and_invalid_payloads() {
        assert!(layout_binary(&[]).is_err());
        assert!(layout_binary(&[0u8; 40]).is_err());
    }

    #[test]
    fn binary_elk_alias_fallback_guards_trigger_pre_layout() {
        ensure_initialized();

        let fallback_graphs = [
            // #1: elk.insideSelfLoops.yo standalone on edge
            json!({
                "id": "g",
                "layoutOptions": { "algorithm": "layered" },
                "children": [{ "id": "a", "width": 140, "height": 32 }],
                "edges": [{
                    "id": "e",
                    "sources": ["a"],
                    "targets": ["a"],
                    "layoutOptions": { "elk.insideSelfLoops.yo": "true" }
                }]
            }),
            // bare insideSelfLoops.yo on edge
            json!({
                "id": "g",
                "layoutOptions": { "algorithm": "layered" },
                "children": [{ "id": "a", "width": 140, "height": 32 }],
                "edges": [{
                    "id": "e",
                    "sources": ["a"],
                    "targets": ["a"],
                    "layoutOptions": { "insideSelfLoops.yo": true }
                }]
            }),
            // elk.insideSelfLoops.activate on node (without yo)
            json!({
                "id": "g",
                "children": [{
                    "id": "a",
                    "width": 40,
                    "height": 40,
                    "layoutOptions": { "elk.insideSelfLoops.activate": "true" }
                }]
            }),
            // elk.nodeSize.constraints with PORTS + PORT_LABELS
            json!({
                "id": "g",
                "children": [{
                    "id": "a",
                    "width": 40,
                    "height": 40,
                    "layoutOptions": { "elk.nodeSize.constraints": "PORTS PORT_LABELS" }
                }]
            }),
            // elk.json.shapeCoords / edgeCoords
            json!({
                "id": "g",
                "layoutOptions": { "elk.json.shapeCoords": "ROOT" },
                "children": [{ "id": "a", "width": 20, "height": 20 }]
            }),
            json!({
                "id": "g",
                "layoutOptions": { "elk.json.edgeCoords": "ROOT" },
                "children": [{ "id": "a", "width": 20, "height": 20 }]
            }),
        ];

        for (idx, g) in fallback_graphs.iter().enumerate() {
            let (bin_in, _) = TestEncoder::encode(g);
            let hdr = ParsedHeader::parse(&bin_in).unwrap();
            let imported = import_binary_graph(&bin_in, &hdr).unwrap();
            assert!(
                imported.needs_fallback,
                "fallback case {idx} should trigger pre-layout needs_fallback"
            );
            let bin_out = layout_binary(&bin_in).unwrap();
            assert_eq!(bin_out.len(), 4, "fallback case {idx} output len");
            assert_eq!(
                read_u32(&bin_out, 0),
                STATUS_FALLBACK_JSON,
                "fallback case {idx} status"
            );
        }

        // elk.hierarchyHandling sets include_children_hint pre-layout
        let hierarchy_graph = json!({
            "id": "g",
            "layoutOptions": { "elk.hierarchyHandling": "INCLUDE_CHILDREN" },
            "children": [{ "id": "a", "width": 20, "height": 20 }]
        });
        let (bin_in, _) = TestEncoder::encode(&hierarchy_graph);
        let hdr = ParsedHeader::parse(&bin_in).unwrap();
        let imported = import_binary_graph(&bin_in, &hdr).unwrap();
        assert!(!imported.needs_fallback);
        assert!(imported.include_children_hint);
    }

    #[test]
    fn binary_layout_covers_0125_regressions() {
        // #2a: LongEdgeJoiner under ALTERNATING unzipping
        // #2b: NetworkSimplexPlacer PORT_POSITION + spacing.portsSurrounding
        // #2c: Interactive crossing min with self-loop + NetworkSimplex
        // #3a: Box GROUP_MIXED equal-area PQ order
        // #3b: Whitespace-trimmed Double option (" 50")
        // #3c: Box spacing.nodeNode f32 rounding ("33.3")
        // #3d: Random f32 option + RAND_FACT rounding
        // #4: Negative-zero / normal geometry parity via binary protocol
        let cases = [
            json!({
                "id": "g",
                "layoutOptions": { "layered.layerUnzipping.strategy": "ALTERNATING" },
                "children": [
                    { "id": "a" },
                    {
                        "id": "b",
                        "width": 90,
                        "layoutOptions": { "portConstraints": "FIXED_POS" },
                        "ports": [{ "id": "p0" }, { "id": "p3", "x": -20 }]
                    }
                ],
                "edges": [
                    { "id": "e0", "sources": ["p3"], "targets": ["a"] },
                    { "id": "e1", "sources": ["p3"], "targets": ["a"] }
                ]
            }),
            json!({
                "id": "g",
                "layoutOptions": {
                    "algorithm": "layered",
                    "layered.nodePlacement.strategy": "NETWORK_SIMPLEX",
                    "spacing.portsSurrounding": "[top=8,left=8,bottom=8,right=8]"
                },
                "children": [{
                    "id": "a",
                    "width": 30,
                    "height": 30,
                    "layoutOptions": {
                        "layered.nodePlacement.networkSimplex.nodeFlexibility": "PORT_POSITION"
                    },
                    "ports": [
                        { "id": "p", "width": 20, "height": 20 },
                        { "id": "q", "width": 20, "height": 30 },
                        { "id": "r", "width": 20, "height": 20 }
                    ]
                }]
            }),
            json!({
                "id": "g",
                "layoutOptions": {
                    "algorithm": "layered",
                    "layered.crossingMinimization.strategy": "INTERACTIVE",
                    "layered.nodePlacement.strategy": "NETWORK_SIMPLEX",
                    "layered.nodePlacement.networkSimplex.nodeFlexibility.default": "NODE_SIZE"
                },
                "children": [
                    { "id": "a", "x": 90, "y": 90, "width": 40, "height": 10 },
                    { "id": "b", "x": 40, "y": 90, "width": 10, "height": 90 }
                ],
                "edges": [
                    { "id": "e0", "sources": ["b"], "targets": ["a"] },
                    { "id": "e1", "sources": ["a"], "targets": ["a"] }
                ]
            }),
            json!({
                "id": "g",
                "layoutOptions": {
                    "algorithm": "box",
                    "box.packingMode": "GROUP_MIXED"
                },
                "children": [
                    { "id": "a", "width": 30, "height": 30 },
                    { "id": "b", "width": 30, "height": 30 },
                    { "id": "c", "width": 20, "height": 120 },
                    { "id": "d", "width": 10, "height": 30 }
                ]
            }),
            json!({
                "id": "g",
                "layoutOptions": {
                    "algorithm": "box",
                    "spacing.nodeNode": " 50"
                },
                "children": [
                    { "id": "a", "width": 10, "height": 10 },
                    { "id": "b", "width": 10, "height": 10 }
                ]
            }),
            json!({
                "id": "g",
                "layoutOptions": {
                    "algorithm": "box",
                    "spacing.nodeNode": "33.3"
                },
                "children": [
                    { "id": "a", "width": 20, "height": 10 },
                    { "id": "b", "width": 15, "height": 10 }
                ]
            }),
            json!({
                "id": "r6",
                "layoutOptions": {
                    "algorithm": "random",
                    "aspectRatio": "1.3",
                    "spacing.nodeNode": "33.3",
                    "randomSeed": "7"
                },
                "children": [
                    { "id": "a", "width": 20, "height": 10 },
                    { "id": "b", "width": 15, "height": 12 }
                ],
                "edges": [
                    { "id": "e0", "sources": ["a"], "targets": ["b"] }
                ]
            }),
            json!({
                "id": "g_neg_zero",
                "layoutOptions": { "algorithm": "layered" },
                "children": [{ "id": "a", "x": -0.0, "y": -0.0, "width": 20, "height": 20 }]
            }),
        ];

        for (idx, g) in cases.iter().enumerate() {
            let expected: Value =
                serde_json::from_str(&layout_json(&g.to_string(), "{}").unwrap()).unwrap();
            let (bin_in, enc) = TestEncoder::encode(g);
            let bin_out = layout_binary(&bin_in).unwrap();
            assert_eq!(read_u32(&bin_out, 0), STATUS_OK, "case {idx} status");

            // Root + all direct children geometry must match layout_json identically.
            assert_eq!(
                read_f64(&bin_out, 4),
                expected["x"].as_f64().unwrap(),
                "case {idx} root x"
            );
            assert_eq!(
                read_f64(&bin_out, 12),
                expected["y"].as_f64().unwrap(),
                "case {idx} root y"
            );
            assert_eq!(
                read_f64(&bin_out, 20),
                expected["width"].as_f64().unwrap(),
                "case {idx} root width"
            );
            assert_eq!(
                read_f64(&bin_out, 28),
                expected["height"].as_f64().unwrap(),
                "case {idx} root height"
            );

            let children = expected["children"].as_array().unwrap();
            assert_eq!(enc.nodes.len(), children.len() + 1);
            for (ci, child) in children.iter().enumerate() {
                let off = 4 + (ci + 1) * 32;
                assert_eq!(
                    read_f64(&bin_out, off),
                    child["x"].as_f64().unwrap(),
                    "case {idx} child {ci} x"
                );
                assert_eq!(
                    read_f64(&bin_out, off + 8),
                    child["y"].as_f64().unwrap(),
                    "case {idx} child {ci} y"
                );
                assert_eq!(
                    read_f64(&bin_out, off + 16),
                    child["width"].as_f64().unwrap(),
                    "case {idx} child {ci} width"
                );
                assert_eq!(
                    read_f64(&bin_out, off + 24),
                    child["height"].as_f64().unwrap(),
                    "case {idx} child {ci} height"
                );
            }

            // Check ports geometry when present.
            let mut port_idx = 0usize;
            let ports_base = 4 + enc.nodes.len() * 32;
            for child in children {
                if let Some(ports) = child.get("ports").and_then(Value::as_array) {
                    for port in ports {
                        let off = ports_base + port_idx * 32;
                        assert_eq!(
                            read_f64(&bin_out, off),
                            port["x"].as_f64().unwrap(),
                            "case {idx} port {port_idx} x"
                        );
                        assert_eq!(
                            read_f64(&bin_out, off + 8),
                            port["y"].as_f64().unwrap(),
                            "case {idx} port {port_idx} y"
                        );
                        port_idx += 1;
                    }
                }
            }
            assert_eq!(port_idx, enc.ports.len());
        }
    }

    fn collect_nodes_pre_order<'a>(node: &'a Value, nodes: &mut Vec<&'a Value>) {
        nodes.push(node);
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            for child in children {
                collect_nodes_pre_order(child, nodes);
            }
        }
    }

    fn collect_edges_in_encoder_order<'a>(node: &'a Value, edges: &mut Vec<&'a Value>) {
        if let Some(own) = node.get("edges").and_then(Value::as_array) {
            edges.extend(own.iter());
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            for child in children {
                collect_edges_in_encoder_order(child, edges);
            }
        }
    }

    /// The reference values went through a JSON text round trip, which `serde_json` only
    /// parses back exactly with its `float_roundtrip` feature: the last bit can differ, so the
    /// tolerance grows with the value (one unit in the last place of `1e7` is `1.9e-9`).
    fn assert_matches_json(actual: f64, expected: &Value, label: &str) {
        // `null` in the JSON output is a value that is not finite.
        if expected.is_null() {
            assert!(
                actual.is_nan(),
                "{label}: expected NaN for null, got {actual}"
            );
            return;
        }
        let expected = expected.as_f64().unwrap();
        assert!(
            (actual - expected).abs() <= 1e-9 * expected.abs().max(1.0),
            "{label}: expected {expected}, got {actual}"
        );
    }

    #[test]
    fn binary_layout_covers_hierarchy_parity_regressions() {
        // `outer -> a` ends on the compound node, `da -> a` crosses its border.
        let graph = |layout_options: Value| {
            json!({
                "id": "root",
                "layoutOptions": layout_options,
                "children": [
                    { "id": "outer", "children": [{ "id": "da", "width": 152, "height": 44 }] },
                    { "id": "a", "width": 152, "height": 44 }
                ],
                "edges": [
                    { "id": "outer-a", "sources": ["outer"], "targets": ["a"] },
                    { "id": "da-a", "sources": ["da"], "targets": ["a"] }
                ]
            })
        };
        // (graph, start x of `outer-a`, y of `a`, section count of `da-a`), from ELK Java 0.12.2
        let cases = [
            // SEPARATE_CHILDREN (explicit and as the default): `da-a` stays unrouted.
            (
                graph(json!({
                    "elk.algorithm": "layered", "elk.direction": "DOWN",
                    "elk.hierarchyHandling": "SEPARATE_CHILDREN"
                })),
                100.0,
                100.0,
                0usize,
            ),
            (
                graph(json!({ "elk.algorithm": "layered", "elk.direction": "DOWN" })),
                100.0,
                100.0,
                0usize,
            ),
            // spacing.baseValue scales the layer distance.
            (
                graph(json!({
                    "elk.algorithm": "layered", "elk.direction": "DOWN", "spacing.baseValue": 40
                })),
                100.0,
                120.0,
                0usize,
            ),
            // INCLUDE_CHILDREN: the port of `outer-a` sits beside the border crossing.
            (
                graph(json!({
                    "elk.algorithm": "layered", "elk.direction": "DOWN",
                    "elk.hierarchyHandling": "INCLUDE_CHILDREN", "spacing.baseValue": 40
                })),
                113.33333333333334,
                125.0,
                1usize,
            ),
        ];

        for (idx, (g, own_start_x, a_y, crossing_sections)) in cases.iter().enumerate() {
            let expected: Value =
                serde_json::from_str(&layout_json(&g.to_string(), "{}").unwrap()).unwrap();
            let (bin_in, enc) = TestEncoder::encode(g);
            let bin_out = layout_binary(&bin_in).unwrap();
            assert_eq!(read_u32(&bin_out, 0), STATUS_OK, "case {idx} status");
            assert!(enc.ports.is_empty() && enc.labels.is_empty());

            // Node geometry, in the encoder's pre-order: root, outer, da, a.
            let mut nodes = Vec::new();
            collect_nodes_pre_order(&expected, &mut nodes);
            assert_eq!(nodes.len(), enc.nodes.len());
            for (ni, node) in nodes.iter().enumerate() {
                let off = 4 + ni * 32;
                for (fi, field) in ["x", "y", "width", "height"].iter().enumerate() {
                    assert_matches_json(
                        read_f64(&bin_out, off + fi * 8),
                        &node[field],
                        &format!("case {idx} node {ni} {field}"),
                    );
                }
            }
            assert_eq!(nodes[3]["id"], "a");
            assert!(
                (read_f64(&bin_out, 4 + 3 * 32 + 8) - a_y).abs() <= 1e-6,
                "case {idx} y of a"
            );

            // Edge records: container, section count, junction point count, sections.
            let mut edges = Vec::new();
            collect_edges_in_encoder_order(&expected, &mut edges);
            assert_eq!(edges.len(), enc.edges.len());
            let mut off = 4 + enc.nodes.len() * 32;
            for (ei, edge) in edges.iter().enumerate() {
                let sections = edge
                    .get("sections")
                    .and_then(Value::as_array)
                    .map_or(&[][..], Vec::as_slice);
                let container = read_u32(&bin_out, off) as usize;
                assert_eq!(
                    nodes[container]["id"], edge["container"],
                    "case {idx} edge {ei} container"
                );
                assert_eq!(
                    read_u32(&bin_out, off + 4) as usize,
                    sections.len(),
                    "case {idx} edge {ei} section count"
                );
                assert_eq!(read_u32(&bin_out, off + 8), 0, "case {idx} edge {ei} junctions");
                off += 12;

                if ei == 0 {
                    assert_eq!(edge["id"], "outer-a");
                    assert_eq!(sections.len(), 1, "case {idx} outer-a is routed");
                    assert!(
                        (read_f64(&bin_out, off) - own_start_x).abs() <= 1e-6,
                        "case {idx} start x of outer-a"
                    );
                } else {
                    assert_eq!(edge["id"], "da-a");
                    assert_eq!(sections.len(), *crossing_sections, "case {idx} da-a sections");
                }

                for (si, section) in sections.iter().enumerate() {
                    let points = [
                        (&section["startPoint"], off),
                        (&section["endPoint"], off + 16),
                    ];
                    for (point, point_off) in points {
                        let label = format!("case {idx} edge {ei} section {si}");
                        assert_matches_json(read_f64(&bin_out, point_off), &point["x"], &label);
                        assert_matches_json(read_f64(&bin_out, point_off + 8), &point["y"], &label);
                    }
                    // Skip the start/end points and the incoming/outgoing shape references.
                    off += 40;
                    let bends = section
                        .get("bendPoints")
                        .and_then(Value::as_array)
                        .map_or(&[][..], Vec::as_slice);
                    assert_eq!(
                        read_u32(&bin_out, off) as usize,
                        bends.len(),
                        "case {idx} edge {ei} section {si} bend count"
                    );
                    off += 4;
                    for bend in bends {
                        let label = format!("case {idx} edge {ei} section {si} bend");
                        assert_matches_json(read_f64(&bin_out, off), &bend["x"], &label);
                        assert_matches_json(read_f64(&bin_out, off + 8), &bend["y"], &label);
                        off += 16;
                    }
                }
            }
            assert_eq!(off, bin_out.len(), "case {idx} consumed the whole output");
        }
    }

    /// The ports of all nodes, in the pre-order in which the encoder visits the nodes.
    fn collect_ports_in_encoder_order<'a>(node: &'a Value, ports: &mut Vec<&'a Value>) {
        if let Some(own) = node.get("ports").and_then(Value::as_array) {
            ports.extend(own.iter());
        }
        if let Some(children) = node.get("children").and_then(Value::as_array) {
            for child in children {
                collect_ports_in_encoder_order(child, ports);
            }
        }
    }

    #[test]
    fn binary_layout_covers_layered_java_parity_fixtures() {
        // `layered_java_parity_fixtures_test.rs` compares `layout_json` with ELK Java; here
        // the binary path has to agree with it.
        check_binary_layout_of_java_parity_fixtures("layered_java_parity");
    }

    #[test]
    fn hierarchy_handling_is_read_like_the_option_on_every_path() {
        // Java takes an option under its id or a suffix of it, and parses
        // `elk.hierarchyHandling` `1` as the ordinal of `INCLUDE_CHILDREN`. So do the option
        // setters. The readers of the option for the Rust-only adjustments (a node of 24 x 24
        // with a point child is compacted unless the graph has `INCLUDE_CHILDREN`, and the
        // binary path hands such a graph over to `layout_json`) must read it the same way on
        // the stream path, the DOM path (global options) and the binary path. Java gives the
        // node the width 24 for `INCLUDE_CHILDREN` and 4 for `SEPARATE_CHILDREN`. A value that
        // Java does not parse (lower case) leaves the value of an earlier key (Java gives 24
        // for the two keys below).
        let graph = |options: Value| {
            json!({
                "id": "root",
                "layoutOptions": options,
                "children": [
                    { "id": "a", "width": 20, "height": 20 },
                    {
                        "id": "p", "width": 24, "height": 24,
                        "ports": [
                            { "id": "p1", "x": 0, "y": 12, "width": 0, "height": 0 },
                            { "id": "p2", "x": 24, "y": 12, "width": 0, "height": 0 }
                        ],
                        "children": [{ "id": "c", "x": 12, "y": 12, "width": 0, "height": 0 }],
                        "edges": [
                            { "id": "e3", "sources": ["p1"], "targets": ["c"] },
                            { "id": "e4", "sources": ["c"], "targets": ["p2"] }
                        ]
                    },
                    { "id": "b", "width": 20, "height": 20 }
                ],
                "edges": [
                    { "id": "e1", "sources": ["a"], "targets": ["p1"] },
                    { "id": "e2", "sources": ["p2"], "targets": ["b"] }
                ]
            })
        };
        // Without the options, which the output repeats (a global option on every element).
        fn without_options(value: &mut Value) {
            match value {
                Value::Object(map) => {
                    map.remove("layoutOptions");
                    map.values_mut().for_each(without_options);
                }
                Value::Array(list) => list.iter_mut().for_each(without_options),
                _ => {}
            }
        }
        let layout = |graph: &Value, options: &str| {
            let output = layout_json(&graph.to_string(), options).unwrap();
            let mut output: Value = serde_json::from_str(&output).unwrap();
            without_options(&mut output);
            output
        };
        // The stream path, and the DOM path with a global option that changes nothing.
        const PATHS: [&str; 2] = ["{}", r#"{"elk.layered.priority.direction":0}"#];

        let expected = layout(
            &graph(json!({ "elk.hierarchyHandling": "INCLUDE_CHILDREN" })),
            "{}",
        );
        assert_eq!(expected["children"][1]["width"].as_f64(), Some(24.0));
        let mut inputs = Vec::new();
        for key in [
            "org.eclipse.elk.hierarchyHandling",
            "elk.hierarchyHandling",
            "hierarchyHandling",
        ] {
            for value in [json!("INCLUDE_CHILDREN"), json!(1)] {
                inputs.push((format!("{key} {value}"), graph(json!({ key: value }))));
            }
        }
        inputs.push((
            "two keys".to_owned(),
            graph(json!({
                "elk.hierarchyHandling": "INCLUDE_CHILDREN",
                "hierarchyHandling": "include_children"
            })),
        ));
        for (label, input) in &inputs {
            for path in PATHS {
                assert_eq!(layout(input, path), expected, "{label} {path}");
            }

            let (bin_in, enc) = TestEncoder::encode(input);
            let bin_out = layout_binary(&bin_in).unwrap();
            assert_eq!(read_u32(&bin_out, 0), STATUS_OK, "{label}");
            let mut nodes = Vec::new();
            collect_nodes_pre_order(&expected, &mut nodes);
            assert_eq!(nodes.len(), enc.nodes.len());
            for (ni, node) in nodes.iter().enumerate() {
                for (fi, field) in ["x", "y", "width", "height"].iter().enumerate() {
                    assert_matches_json(
                        read_f64(&bin_out, 4 + ni * 32 + fi * 8),
                        &node[field],
                        &format!("{label}: node {} {field}", node["id"]),
                    );
                }
            }
        }
        // A global option, which the DOM path writes into the graph under its key.
        for global in [
            r#"{"elk.hierarchyHandling":"INCLUDE_CHILDREN"}"#,
            r#"{"elk.hierarchyHandling":1}"#,
        ] {
            assert_eq!(layout(&graph(json!({})), global), expected, "{global}");
        }

        for path in PATHS {
            let separate = layout(
                &graph(json!({ "elk.hierarchyHandling": "SEPARATE_CHILDREN" })),
                path,
            );
            assert_eq!(
                separate["children"][1]["width"].as_f64(),
                Some(4.0),
                "{path}"
            );
        }
    }

    #[test]
    fn binary_layout_covers_algorithms_java_parity_fixtures() {
        // The same for `algorithms_java_parity_fixtures_test.rs`.
        check_binary_layout_of_java_parity_fixtures("algorithms_java_parity");
    }

    /// Whether `layout_json` takes a graph with sections in its input: the end point of the
    /// first section of an edge without a port says where its port is on a node with fixed
    /// port sides, the fixed layout computes junction points from the sections, and the
    /// random layout rejects an edge with two sections.
    fn takes_input_sections(name: &str) -> bool {
        name.starts_with("edge_section_end_point_")
            || name.starts_with("fixed_junction_point_")
            || name == "random_two_sections"
    }

    /// Whether the binary path hands the graph of the case over to `layout_json`: a graph with
    /// inside self loops, and so the case for the DOM path of `layout_json` (a node with
    /// `insideSelfLoops.activate`).
    fn hands_over_to_layout_json(name: &str) -> bool {
        name.starts_with("inside_self_loop_") || name == "hierarchy_handling_short_key_dom_path"
    }

    /// Whether the case is an error of the JSON importer for an edge that the JS encoder does
    /// not encode (an edge without a source or target, or in the `source`/`target` form).
    fn is_json_import_error(name: &str) -> bool {
        name.starts_with("json_import_")
    }

    /// Lays out the cases of `tests/<directory_name>` through `layout_json` and through the
    /// binary path and compares the two.
    fn check_binary_layout_of_java_parity_fixtures(directory_name: &str) {
        let directory = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests")
            .join(directory_name);
        let references: Value = serde_json::from_str(
            &std::fs::read_to_string(directory.join("references.json")).unwrap(),
        )
        .unwrap();
        let results = references["results"].as_object().unwrap();
        assert!(!results.is_empty(), "fixtures are missing");

        // Whether an edge of the graph has `sections` in the input, or is not an edge with
        // `sources` and `targets`. The JS encoder (`binary-codec.js`) does not encode such a
        // graph and uses `layout_json` instead: the binary format has no input sections (the
        // end point of the first section says where the port of an edge without one is on a
        // node with fixed port sides) and no edges in the `source`/`target` form, and the JSON
        // importer reports an edge without a source or target.
        fn has_input_sections(node: &Value) -> bool {
            let non_empty = |edge: &Value, key: &str| {
                edge.get(key)
                    .and_then(Value::as_array)
                    .is_some_and(|list| !list.is_empty())
            };
            let in_edges = node["edges"].as_array().is_some_and(|edges| {
                edges.iter().any(|edge| {
                    edge.get("sections").is_some()
                        || !non_empty(edge, "sources")
                        || !non_empty(edge, "targets")
                })
            });
            in_edges
                || node["children"]
                    .as_array()
                    .is_some_and(|children| children.iter().any(has_input_sections))
        }

        let mut layouts = 0;
        let mut fallbacks = 0;
        let mut json_only = 0;
        let mut errors = 0;
        for (name, java_result) in results {
            let input = std::fs::read_to_string(directory.join(format!("{name}.input.json")))
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            let graph: Value = serde_json::from_str(&input).unwrap();
            if has_input_sections(&graph) {
                assert!(
                    takes_input_sections(name) || is_json_import_error(name),
                    "{name}"
                );
                json_only += 1;
                continue;
            }
            let (bin_in, enc) = TestEncoder::encode(&graph);

            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = sender.send((layout_json(&input, "{}"), layout_binary(&bin_in)));
            });
            let (json_out, bin_out) = receiver
                .recv_timeout(std::time::Duration::from_secs(30))
                .unwrap_or_else(|_| panic!("{name}: the layout did not finish"));

            if java_result != "layout" {
                // ELK Java fails for the graph: both paths report the same error, unless
                // the binary path hands the graph over to `layout_json`.
                let json_error = json_out.expect_err("layout_json must fail");
                assert!(json_error.starts_with("org.eclipse.elk.core."), "{name}: {json_error}");
                match bin_out {
                    Err(bin_error) => assert_eq!(bin_error, json_error, "{name}"),
                    Ok(bin_out) => {
                        assert_eq!(read_u32(&bin_out, 0), STATUS_FALLBACK_JSON, "{name}")
                    }
                }
                errors += 1;
                continue;
            }

            let expected: Value = serde_json::from_str(&json_out.unwrap()).unwrap();
            let bin_out = bin_out.unwrap_or_else(|error| panic!("{name}: {error}"));
            if read_u32(&bin_out, 0) == STATUS_FALLBACK_JSON {
                assert!(hands_over_to_layout_json(name), "{name}");
                fallbacks += 1;
                continue;
            }
            assert_eq!(read_u32(&bin_out, 0), STATUS_OK, "{name}");

            let mut nodes = Vec::new();
            collect_nodes_pre_order(&expected, &mut nodes);
            assert_eq!(nodes.len(), enc.nodes.len(), "{name}: node count");
            for (ni, node) in nodes.iter().enumerate() {
                for (fi, field) in ["x", "y", "width", "height"].iter().enumerate() {
                    assert_matches_json(
                        read_f64(&bin_out, 4 + ni * 32 + fi * 8),
                        &node[field],
                        &format!("{name} node {} {field}", node["id"]),
                    );
                }
            }

            let mut ports = Vec::new();
            collect_ports_in_encoder_order(&expected, &mut ports);
            assert_eq!(ports.len(), enc.ports.len(), "{name}: port count");
            let port_off = 4 + enc.nodes.len() * 32;
            for (pi, port) in ports.iter().enumerate() {
                for (fi, field) in ["x", "y"].iter().enumerate() {
                    assert_matches_json(
                        read_f64(&bin_out, port_off + pi * 32 + fi * 8),
                        &port[field],
                        &format!("{name} port {} {field}", port["id"]),
                    );
                }
            }
            layouts += 1;
        }
        // Every case took the path of its kind, as `references.json` and its name say.
        let count = |is_kind: &dyn Fn(&str, &Value) -> bool| {
            results
                .iter()
                .filter(|(name, java_result)| is_kind(name, java_result))
                .count()
        };
        assert_eq!(
            errors,
            count(&|name, java_result| java_result != "layout"
                && !takes_input_sections(name)
                && !is_json_import_error(name))
        );
        assert_eq!(
            fallbacks,
            count(&|name, java_result| java_result == "layout"
                && hands_over_to_layout_json(name))
        );
        assert_eq!(
            json_only,
            count(&|name, _| takes_input_sections(name) || is_json_import_error(name))
        );
        assert!(layouts > 0);
        assert_eq!(layouts + fallbacks + json_only + errors, results.len());
    }

    #[test]
    fn binary_layout_covers_port_self_loop_and_no_layout_endpoint() {
        // An edge from a port to the same port, beside an unconnected node. The layout
        // used to block, so run it with a time limit.
        let self_loop = json!({
            "id": "root",
            "layoutOptions": { "elk.algorithm": "layered" },
            "children": [
                { "id": "c", "width": 60, "height": 40,
                  "ports": [{ "id": "p3", "width": 5, "height": 5 }] },
                { "id": "d", "width": 60, "height": 40 }
            ],
            "edges": [{ "id": "l2", "sources": ["p3"], "targets": ["p3"] }]
        });
        let (bin_in, enc) = TestEncoder::encode(&self_loop);
        let json_in = self_loop.to_string();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send((layout_json(&json_in, "{}"), layout_binary(&bin_in)));
        });
        let (json_out, bin_out) = receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("the layout did not finish");
        let expected: Value = serde_json::from_str(&json_out.unwrap()).unwrap();
        let bin_out = bin_out.unwrap();
        assert_eq!(read_u32(&bin_out, 0), STATUS_OK);

        // Node geometry in the encoder's pre-order (root, c, d), then the port of `c`.
        let mut nodes = Vec::new();
        collect_nodes_pre_order(&expected, &mut nodes);
        assert_eq!(nodes.len(), enc.nodes.len());
        for (ni, node) in nodes.iter().enumerate() {
            for (fi, field) in ["x", "y", "width", "height"].iter().enumerate() {
                assert_matches_json(
                    read_f64(&bin_out, 4 + ni * 32 + fi * 8),
                    &node[field],
                    &format!("node {ni} {field}"),
                );
            }
        }
        assert_eq!(enc.ports.len(), 1);
        let port = &expected["children"][0]["ports"][0];
        let port_off = 4 + enc.nodes.len() * 32;
        assert_matches_json(read_f64(&bin_out, port_off), &port["x"], "port x");
        assert_matches_json(read_f64(&bin_out, port_off + 8), &port["y"], "port y");

        // The self loop is routed: one section in the root graph.
        let edge_off = port_off + enc.ports.len() * 32;
        assert_eq!(read_u32(&bin_out, edge_off), 0, "container of l2");
        assert_eq!(read_u32(&bin_out, edge_off + 4), 1, "section count of l2");
        let section = &expected["edges"][0]["sections"][0];
        assert_matches_json(
            read_f64(&bin_out, edge_off + 12),
            &section["startPoint"]["x"],
            "start x of l2",
        );
        assert_matches_json(
            read_f64(&bin_out, edge_off + 20),
            &section["startPoint"]["y"],
            "start y of l2",
        );

        // Flat import: an edge to a node that is excluded from layout is an error.
        let no_layout = json!({
            "id": "root",
            "layoutOptions": { "elk.algorithm": "layered" },
            "children": [
                { "id": "a", "width": 60, "height": 40 },
                { "id": "c", "width": 60, "height": 40,
                  "layoutOptions": { "elk.noLayout": true } }
            ],
            "edges": [{ "id": "ac", "sources": ["a"], "targets": ["c"] }]
        });
        let (bin_in, _) = TestEncoder::encode(&no_layout);
        let error = layout_binary(&bin_in).expect_err("expected UnsupportedGraphException");
        assert!(
            error.contains("org.eclipse.elk.core.UnsupportedGraphException")
                && error.contains("edge ElkEdge \"ac\" "),
            "{error}"
        );
    }
}
