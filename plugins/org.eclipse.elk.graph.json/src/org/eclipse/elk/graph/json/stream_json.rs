//! Zero-DOM single-pass streaming JSON importer & direct serializer for `layout_json`.
//!
//! Parses standard ELK JSON directly from `&str` into `ElkGraph` + compact flat metadata
//! without constructing an intermediate `serde_json::Value` / `BTreeMap` DOM, runs layout,
//! and streams lexicographically sorted JSON directly into the output byte buffer.
//!
//! Any non-standard feature (custom/extra fields, pre-authored `sections`, primitive
//! `source`/`target` edges, `individualSpacings`, numeric IDs, duplicate keys, malformed
//! inputs, coordinate-mode overrides, inside self-loops, `PORTS+PORT_LABELS` fixed-order
//! checks, or passthrough compaction) cleanly returns `Ok(false)` so `layout_json_into`
//! transparently falls back to the full `serde_json::Value` DOM path with 100% parity.

use std::borrow::Cow;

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
    ElkConnectableShapeRef, ElkEdge, ElkEdgeRef, ElkEdgeSectionRef, ElkGraphElementRef,
    ElkLabelRef, ElkNodeRef, ElkPortRef, ElkShape,
};

use super::json_importer::{
    include_children_option, is_true_option, parse_direction_option, resolve_property_optional,
    serde_json_map_is_sorted, size_constraints_have_ports_and_port_labels, write_i64,
    write_json_f64, write_json_str, write_point, write_u64,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ensure_sufficient_stack;

const MAX_NESTING_DEPTH: usize = 128;

#[inline]
fn double_value_valid(value: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OptionsKeyKind {
    None,
    LayoutOptions,
    Properties,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OptionScope {
    RootNode,
    ChildNode,
    Edge,
    Other,
}

enum OptVal<'a> {
    Str(Cow<'a, str>),
    Int(i64),
    UInt(u64),
    Float(f64),
    Bool(bool),
    Null,
}

impl<'a> OptVal<'a> {
    fn as_option_str<'b>(&'b self, scratch: &'b mut String) -> &'b str {
        match self {
            OptVal::Str(s) => s.as_ref(),
            OptVal::Bool(true) => "true",
            OptVal::Bool(false) => "false",
            OptVal::Null => "null",
            OptVal::Int(v) => {
                scratch.clear();
                use std::fmt::Write;
                let _ = write!(scratch, "{v}");
                scratch.as_str()
            }
            OptVal::UInt(v) => {
                scratch.clear();
                use std::fmt::Write;
                let _ = write!(scratch, "{v}");
                scratch.as_str()
            }
            OptVal::Float(v) => {
                scratch.clear();
                use std::fmt::Write;
                let _ = write!(scratch, "{v}");
                scratch.as_str()
            }
        }
    }

    fn write_json(&self, out: &mut Vec<u8>) {
        match self {
            OptVal::Str(s) => write_json_str(out, s),
            OptVal::Int(v) => write_i64(out, *v),
            OptVal::UInt(v) => write_u64(out, *v),
            OptVal::Float(v) => write_json_f64(out, *v),
            OptVal::Bool(true) => out.extend_from_slice(b"true"),
            OptVal::Bool(false) => out.extend_from_slice(b"false"),
            OptVal::Null => out.extend_from_slice(b"null"),
        }
    }
}

struct CachedStreamOption {
    metadata: Option<LayoutOptionData>,
    scalars: FxHashMap<String, Option<PropertyValue>>,
}

struct StreamOptionSetter {
    cache: FxHashMap<String, CachedStreamOption>,
    scratch: String,
    include_children_hint: bool,
    needs_fallback: bool,
}

impl StreamOptionSetter {
    fn new() -> Self {
        Self {
            cache: FxHashMap::default(),
            scratch: String::with_capacity(32),
            include_children_hint: false,
            needs_fallback: false,
        }
    }

    fn apply_slice(
        &mut self,
        entries: &mut [(Cow<'_, str>, OptVal<'_>)],
        scope: OptionScope,
        properties: &mut MapPropertyHolder,
    ) {
        if entries.is_empty() {
            return;
        }
        // Sort entries lexicographically (matching serde_json::Map BTreeMap order)
        // and reject duplicate keys by falling back to DOM.
        if entries.len() > 1 {
            let mut strictly_sorted = true;
            for w in entries.windows(2) {
                match w[0].0.as_ref().cmp(w[1].0.as_ref()) {
                    std::cmp::Ordering::Less => {}
                    std::cmp::Ordering::Equal => {
                        self.needs_fallback = true;
                        return;
                    }
                    std::cmp::Ordering::Greater => {
                        strictly_sorted = false;
                        break;
                    }
                }
            }
            if !strictly_sorted {
                entries.sort_unstable_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()));
                for w in entries.windows(2) {
                    if w[0].0.as_ref() == w[1].0.as_ref() {
                        self.needs_fallback = true;
                        return;
                    }
                }
            }
        }

        let is_root = scope == OptionScope::RootNode;
        let is_node = matches!(scope, OptionScope::RootNode | OptionScope::ChildNode);
        let is_edge = scope == OptionScope::Edge;

        for (key, val) in entries.iter() {
            let key_str = key.as_ref();
            let val_str = val.as_option_str(&mut self.scratch);

            if key_str == CoreOptions::DIRECTION.id() {
                if let Some(direction) = parse_direction_option(val_str) {
                    properties.set_property(CoreOptions::DIRECTION, Some(direction));
                    continue;
                }
            }

            if !self.cache.contains_key(key_str) {
                self.cache.insert(
                    key_str.to_owned(),
                    CachedStreamOption {
                        metadata: LayoutMetaDataService::get_instance()
                            .get_option_data_by_suffix(key_str),
                        scalars: FxHashMap::default(),
                    },
                );
            }
            let cached = self.cache.get_mut(key_str).expect("option was inserted");
            if let Some(option_data) = &cached.metadata {
                let canonical_id = option_data.id();
                if canonical_id == CoreOptions::JSON_SHAPE_COORDS.id()
                    || canonical_id == CoreOptions::JSON_EDGE_COORDS.id()
                {
                    self.needs_fallback = true;
                    return;
                }
                if is_root && canonical_id == CoreOptions::HIERARCHY_HANDLING.id() {
                    // A value that does not parse leaves the value of an earlier key.
                    if let Some(include_children) = include_children_option(val_str) {
                        self.include_children_hint = include_children;
                    }
                }
                if is_node {
                    if canonical_id == CoreOptions::INSIDE_SELF_LOOPS_ACTIVATE.id()
                        && is_true_option(val_str)
                    {
                        self.needs_fallback = true;
                        return;
                    }
                    if canonical_id == CoreOptions::NODE_SIZE_CONSTRAINTS.id()
                        && matches!(val, OptVal::Str(_))
                        && size_constraints_have_ports_and_port_labels(val_str)
                    {
                        self.needs_fallback = true;
                        return;
                    }
                }
                if is_edge
                    && canonical_id == CoreOptions::INSIDE_SELF_LOOPS_YO.id()
                    && is_true_option(val_str)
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
                    if let Some(parsed) = cached.scalars.get(val_str) {
                        parsed.clone()
                    } else {
                        let parsed = option_data.parse_property_value(val_str);
                        cached.scalars.insert(val_str.to_owned(), parsed.clone());
                        parsed
                    }
                } else {
                    option_data.parse_property_value(val_str)
                };
                if let Some(parsed) = parsed {
                    properties.set_property_value(PropertyId::owned(canonical_id), parsed);
                }
            }
        }
    }
}

struct StreamNode<'a> {
    elk: ElkNodeRef,
    id: Cow<'a, str>,
    has_children_key: bool,
    has_edges_key: bool,
    has_labels_key: bool,
    has_ports_key: bool,
    options_kind: OptionsKeyKind,
    opt_start: u32,
    opt_len: u32,
    children_start: u32,
    children_len: u32,
    ports_start: u32,
    ports_len: u32,
    edges_start: u32,
    edges_len: u32,
    labels_start: u32,
    labels_len: u32,
}

struct StreamPort<'a> {
    elk: ElkPortRef,
    id: Cow<'a, str>,
    has_labels_key: bool,
    options_kind: OptionsKeyKind,
    opt_start: u32,
    opt_len: u32,
    labels_start: u32,
    labels_len: u32,
}

struct StreamEdge<'a> {
    elk: Option<ElkEdgeRef>,
    id: Cow<'a, str>,
    has_labels_key: bool,
    options_kind: OptionsKeyKind,
    opt_start: u32,
    opt_len: u32,
    src_start: u32,
    src_len: u32,
    tgt_start: u32,
    tgt_len: u32,
    labels_start: u32,
    labels_len: u32,
}

struct StreamLabel<'a> {
    elk: Option<ElkLabelRef>,
    id: Option<Cow<'a, str>>,
    text: Option<Cow<'a, str>>,
    has_x: bool,
    has_y: bool,
    has_w: bool,
    has_h: bool,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    options_kind: OptionsKeyKind,
    opt_start: u32,
    opt_len: u32,
}

struct StreamGraph<'a> {
    nodes: Vec<StreamNode<'a>>,
    ports: Vec<StreamPort<'a>>,
    edges: Vec<StreamEdge<'a>>,
    labels: Vec<StreamLabel<'a>>,
    child_indices: Vec<u32>,
    endpoints: Vec<Cow<'a, str>>,
    options: Vec<(Cow<'a, str>, OptVal<'a>)>,
    include_children_hint: bool,
}

/// Zero-copy RFC 8259 JSON scanner returning `None` to trigger lossless DOM fallback.
struct JsonScanner<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

enum ParsedNumber {
    Int(i64),
    UInt(u64),
    Float(f64),
}

impl ParsedNumber {
    #[inline]
    fn as_f64(&self) -> f64 {
        match *self {
            ParsedNumber::Int(v) => v as f64,
            ParsedNumber::UInt(v) => v as f64,
            ParsedNumber::Float(v) => v,
        }
    }
}

impl<'a> JsonScanner<'a> {
    #[inline]
    fn new(input: &'a str) -> Self {
        Self {
            input,
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    #[inline]
    fn skip_ws(&mut self) {
        let bytes = self.bytes;
        let mut i = self.pos;
        while i < bytes.len() {
            match bytes[i] {
                b' ' | b'\n' | b'\r' | b'\t' => i += 1,
                _ => break,
            }
        }
        self.pos = i;
    }

    #[inline]
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    #[inline]
    fn consume(&mut self, expected: u8) -> Option<()> {
        if self.bytes.get(self.pos) == Some(&expected) {
            self.pos += 1;
            Some(())
        } else {
            None
        }
    }

    #[inline]
    fn expect_colon(&mut self) -> Option<()> {
        self.skip_ws();
        self.consume(b':')?;
        self.skip_ws();
        Some(())
    }

    /// Parse a JSON string token. Unescaped strings borrow directly from `self.input`
    /// with zero allocation; strings containing `\` delegate to `serde_json::from_str`
    /// for full RFC 8259 escape & UTF-16 surrogate-pair fidelity.
    #[inline]
    fn parse_str(&mut self) -> Option<Cow<'a, str>> {
        self.skip_ws();
        let bytes = self.bytes;
        if bytes.get(self.pos) != Some(&b'"') {
            return None;
        }
        let quote_start = self.pos;
        let mut i = quote_start + 1;
        let mut has_escape = false;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'"' {
                self.pos = i + 1;
                if !has_escape {
                    return Some(Cow::Borrowed(&self.input[quote_start + 1..i]));
                }
                let unescaped: String =
                    serde_json::from_str(&self.input[quote_start..self.pos]).ok()?;
                return Some(Cow::Owned(unescaped));
            }
            if b == b'\\' {
                has_escape = true;
                i += 2;
                if i > bytes.len() {
                    return None;
                }
                continue;
            }
            if b < 0x20 {
                return None;
            }
            i += 1;
        }
        None
    }

    /// Parse an RFC 8259 JSON number token strictly.
    #[inline]
    fn parse_number(&mut self) -> Option<ParsedNumber> {
        self.skip_ws();
        let bytes = self.bytes;
        let start = self.pos;
        let mut i = start;
        if i >= bytes.len() {
            return None;
        }
        let neg = bytes[i] == b'-';
        if neg {
            i += 1;
            if i >= bytes.len() {
                return None;
            }
        }
        if bytes[i] == b'0' {
            i += 1;
            // Leading zeros like `01` are invalid JSON.
            if i < bytes.len() && bytes[i].is_ascii_digit() {
                return None;
            }
        } else if bytes[i].is_ascii_digit() {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        } else {
            return None;
        }

        let mut is_float = false;
        if i < bytes.len() && bytes[i] == b'.' {
            is_float = true;
            i += 1;
            if i >= bytes.len() || !bytes[i].is_ascii_digit() {
                return None;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
            is_float = true;
            i += 1;
            if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                i += 1;
            }
            if i >= bytes.len() || !bytes[i].is_ascii_digit() {
                return None;
            }
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }

        self.pos = i;
        let raw = &self.input[start..i];
        if is_float || raw == "-0" {
            let v: f64 = raw.parse().ok()?;
            if !v.is_finite() {
                return None;
            }
            return Some(ParsedNumber::Float(v));
        }
        if neg {
            if let Ok(v) = raw.parse::<i64>() {
                return Some(ParsedNumber::Int(v));
            }
        } else if let Ok(v) = raw.parse::<u64>() {
            return Some(ParsedNumber::UInt(v));
        }
        let v: f64 = raw.parse().ok()?;
        if !v.is_finite() {
            return None;
        }
        Some(ParsedNumber::Float(v))
    }

    #[inline]
    fn parse_f64(&mut self) -> Option<f64> {
        Some(self.parse_number()?.as_f64())
    }

    fn parse_primitive_opt_val(&mut self) -> Option<OptVal<'a>> {
        self.skip_ws();
        match self.peek()? {
            b'"' => Some(OptVal::Str(self.parse_str()?)),
            b't' => {
                if self.bytes.get(self.pos..self.pos + 4) == Some(b"true") {
                    self.pos += 4;
                    Some(OptVal::Bool(true))
                } else {
                    None
                }
            }
            b'f' => {
                if self.bytes.get(self.pos..self.pos + 5) == Some(b"false") {
                    self.pos += 5;
                    Some(OptVal::Bool(false))
                } else {
                    None
                }
            }
            b'n' => {
                if self.bytes.get(self.pos..self.pos + 4) == Some(b"null") {
                    self.pos += 4;
                    Some(OptVal::Null)
                } else {
                    None
                }
            }
            b'-' | b'0'..=b'9' => match self.parse_number()? {
                ParsedNumber::Int(v) => Some(OptVal::Int(v)),
                ParsedNumber::UInt(v) => Some(OptVal::UInt(v)),
                ParsedNumber::Float(v) => Some(OptVal::Float(v)),
            },
            // Objects / arrays inside layoutOptions fall back to DOM for exact error/handling.
            _ => None,
        }
    }
}

struct StreamParser<'a> {
    sc: JsonScanner<'a>,
    graph: StreamGraph<'a>,
    setter: StreamOptionSetter,
    /// Maps node ID -> `(ElkNodeRef, parent_node_idx)` (`u32::MAX` for root).
    node_id_map: FxHashMap<Cow<'a, str>, (ElkNodeRef, u32)>,
    /// Maps port ID -> `(ElkPortRef, owner_parent_node_idx)` (`u32::MAX` if owned by root).
    port_id_map: FxHashMap<Cow<'a, str>, (ElkPortRef, u32)>,
}

impl<'a> StreamParser<'a> {
    fn new(input: &'a str) -> Self {
        let est_nodes = (input.len() / 160).clamp(8, 8192);
        Self {
            sc: JsonScanner::new(input),
            graph: StreamGraph {
                nodes: Vec::with_capacity(est_nodes),
                ports: Vec::new(),
                edges: Vec::with_capacity(est_nodes),
                labels: Vec::new(),
                child_indices: Vec::with_capacity(est_nodes),
                endpoints: Vec::with_capacity(est_nodes * 2),
                options: Vec::new(),
                include_children_hint: false,
            },
            setter: StreamOptionSetter::new(),
            node_id_map: FxHashMap::with_capacity_and_hasher(est_nodes, Default::default()),
            port_id_map: FxHashMap::default(),
        }
    }

    fn parse_root(mut self) -> Option<StreamGraph<'a>> {
        self.sc.skip_ws();
        self.parse_node(None, u32::MAX, 0)?;
        self.sc.skip_ws();
        if self.sc.pos != self.sc.bytes.len() {
            return None;
        }
        if self.setter.needs_fallback {
            return None;
        }
        self.graph.include_children_hint = self.setter.include_children_hint;
        // Pass 2: create edges and edge labels in exact DFS pre-order matching JsonImporter.
        self.attach_edges_dfs(0)?;
        if self.setter.needs_fallback {
            return None;
        }
        Some(self.graph)
    }

    fn parse_options_object(&mut self) -> Option<(u32, u32)> {
        self.sc.consume(b'{')?;
        let start = self.graph.options.len() as u32;
        self.sc.skip_ws();
        if self.sc.peek() == Some(b'}') {
            self.sc.pos += 1;
            return Some((start, 0));
        }
        loop {
            let key = self.sc.parse_str()?;
            self.sc.expect_colon()?;
            let val = self.sc.parse_primitive_opt_val()?;
            self.graph.options.push((key, val));
            self.sc.skip_ws();
            match self.sc.peek()? {
                b',' => {
                    self.sc.pos += 1;
                }
                b'}' => {
                    self.sc.pos += 1;
                    break;
                }
                _ => return None,
            }
        }
        let len = (self.graph.options.len() as u32) - start;
        Some((start, len))
    }

    fn parse_labels_array(&mut self, parent: Option<ElkGraphElementRef>) -> Option<(u32, u32)> {
        self.sc.consume(b'[')?;
        let start = self.graph.labels.len() as u32;
        self.sc.skip_ws();
        if self.sc.peek() == Some(b']') {
            self.sc.pos += 1;
            return Some((start, 0));
        }
        loop {
            self.parse_label(parent.as_ref())?;
            self.sc.skip_ws();
            match self.sc.peek()? {
                b',' => {
                    self.sc.pos += 1;
                }
                b']' => {
                    self.sc.pos += 1;
                    break;
                }
                _ => return None,
            }
        }
        let len = (self.graph.labels.len() as u32) - start;
        Some((start, len))
    }

    fn parse_label(&mut self, parent: Option<&ElkGraphElementRef>) -> Option<()> {
        self.sc.skip_ws();
        self.sc.consume(b'{')?;

        let mut seen: u16 = 0;
        let mut id: Option<Cow<'a, str>> = None;
        let mut text: Option<Cow<'a, str>> = None;
        let mut has_x = false;
        let mut has_y = false;
        let mut has_w = false;
        let mut has_h = false;
        let mut x = 0.0;
        let mut y = 0.0;
        let mut w = 0.0;
        let mut h = 0.0;
        let mut options_kind = OptionsKeyKind::None;
        let mut opt_start = 0u32;
        let mut opt_len = 0u32;

        self.sc.skip_ws();
        if self.sc.peek() == Some(b'}') {
            self.sc.pos += 1;
        } else {
            loop {
                let key = self.sc.parse_str()?;
                self.sc.expect_colon()?;
                match key.as_ref() {
                    "id" => {
                        if (seen & (1 << 0)) != 0 {
                            return None;
                        }
                        seen |= 1 << 0;
                        id = Some(self.sc.parse_str()?);
                    }
                    "text" => {
                        if (seen & (1 << 1)) != 0 {
                            return None;
                        }
                        seen |= 1 << 1;
                        text = Some(self.sc.parse_str()?);
                    }
                    "x" => {
                        if (seen & (1 << 2)) != 0 {
                            return None;
                        }
                        seen |= 1 << 2;
                        has_x = true;
                        x = self.sc.parse_f64()?;
                    }
                    "y" => {
                        if (seen & (1 << 3)) != 0 {
                            return None;
                        }
                        seen |= 1 << 3;
                        has_y = true;
                        y = self.sc.parse_f64()?;
                    }
                    "width" => {
                        if (seen & (1 << 4)) != 0 {
                            return None;
                        }
                        seen |= 1 << 4;
                        has_w = true;
                        w = self.sc.parse_f64()?;
                    }
                    "height" => {
                        if (seen & (1 << 5)) != 0 {
                            return None;
                        }
                        seen |= 1 << 5;
                        has_h = true;
                        h = self.sc.parse_f64()?;
                    }
                    "layoutOptions" => {
                        if options_kind != OptionsKeyKind::None {
                            return None;
                        }
                        options_kind = OptionsKeyKind::LayoutOptions;
                        let (s, l) = self.parse_options_object()?;
                        opt_start = s;
                        opt_len = l;
                    }
                    "properties" => {
                        if options_kind != OptionsKeyKind::None {
                            return None;
                        }
                        options_kind = OptionsKeyKind::Properties;
                        let (s, l) = self.parse_options_object()?;
                        opt_start = s;
                        opt_len = l;
                    }
                    _ => return None,
                }
                self.sc.skip_ws();
                match self.sc.peek()? {
                    b',' => {
                        self.sc.pos += 1;
                    }
                    b'}' => {
                        self.sc.pos += 1;
                        break;
                    }
                    _ => return None,
                }
            }
        }

        let elk = if let Some(parent_ref) = parent {
            let label = ElkGraphUtil::create_label_with_text(
                text.as_deref().unwrap_or("").to_owned(),
                Some(parent_ref.clone()),
            );
            {
                let mut l = label.borrow_mut();
                if let Some(id_str) = id.as_deref() {
                    l.shape().graph_element().set_identifier(Some(id_str.to_owned()));
                }
                if opt_len > 0 {
                    let slice = &mut self.graph.options
                        [opt_start as usize..(opt_start + opt_len) as usize];
                    self.setter.apply_slice(
                        slice,
                        OptionScope::Other,
                        l.shape().graph_element().properties_mut(),
                    );
                    if self.setter.needs_fallback {
                        return None;
                    }
                }
                apply_shape_coords(l.shape(), has_x, x, has_y, y, has_w, w, has_h, h);
            }
            Some(label)
        } else {
            None
        };

        self.graph.labels.push(StreamLabel {
            elk,
            id,
            text,
            has_x,
            has_y,
            has_w,
            has_h,
            x,
            y,
            w,
            h,
            options_kind,
            opt_start,
            opt_len,
        });
        Some(())
    }

    fn parse_port(&mut self, owner: &ElkNodeRef, owner_parent_idx: u32) -> Option<()> {
        self.sc.skip_ws();
        self.sc.consume(b'{')?;

        let port = ElkGraphUtil::create_port(Some(owner.clone()));

        let mut seen: u16 = 0;
        let mut id: Option<Cow<'a, str>> = None;
        let mut has_x = false;
        let mut has_y = false;
        let mut has_w = false;
        let mut has_h = false;
        let mut x = 0.0;
        let mut y = 0.0;
        let mut w = 0.0;
        let mut h = 0.0;
        let mut options_kind = OptionsKeyKind::None;
        let mut opt_start = 0u32;
        let mut opt_len = 0u32;
        let mut has_labels_key = false;
        let mut labels_start = 0u32;
        let mut labels_len = 0u32;

        self.sc.skip_ws();
        if self.sc.peek() == Some(b'}') {
            self.sc.pos += 1;
        } else {
            loop {
                let key = self.sc.parse_str()?;
                self.sc.expect_colon()?;
                match key.as_ref() {
                    "id" => {
                        if (seen & (1 << 0)) != 0 {
                            return None;
                        }
                        seen |= 1 << 0;
                        id = Some(self.sc.parse_str()?);
                    }
                    "x" => {
                        if (seen & (1 << 1)) != 0 {
                            return None;
                        }
                        seen |= 1 << 1;
                        has_x = true;
                        x = self.sc.parse_f64()?;
                    }
                    "y" => {
                        if (seen & (1 << 2)) != 0 {
                            return None;
                        }
                        seen |= 1 << 2;
                        has_y = true;
                        y = self.sc.parse_f64()?;
                    }
                    "width" => {
                        if (seen & (1 << 3)) != 0 {
                            return None;
                        }
                        seen |= 1 << 3;
                        has_w = true;
                        w = self.sc.parse_f64()?;
                    }
                    "height" => {
                        if (seen & (1 << 4)) != 0 {
                            return None;
                        }
                        seen |= 1 << 4;
                        has_h = true;
                        h = self.sc.parse_f64()?;
                    }
                    "layoutOptions" => {
                        if options_kind != OptionsKeyKind::None {
                            return None;
                        }
                        options_kind = OptionsKeyKind::LayoutOptions;
                        let (s, l) = self.parse_options_object()?;
                        opt_start = s;
                        opt_len = l;
                    }
                    "properties" => {
                        if options_kind != OptionsKeyKind::None {
                            return None;
                        }
                        options_kind = OptionsKeyKind::Properties;
                        let (s, l) = self.parse_options_object()?;
                        opt_start = s;
                        opt_len = l;
                    }
                    "labels" => {
                        if has_labels_key {
                            return None;
                        }
                        has_labels_key = true;
                        let (s, l) =
                            self.parse_labels_array(Some(ElkGraphElementRef::Port(port.clone())))?;
                        labels_start = s;
                        labels_len = l;
                    }
                    _ => return None,
                }
                self.sc.skip_ws();
                match self.sc.peek()? {
                    b',' => {
                        self.sc.pos += 1;
                    }
                    b'}' => {
                        self.sc.pos += 1;
                        break;
                    }
                    _ => return None,
                }
            }
        }

        let id = id?;
        if self
            .port_id_map
            .insert(id.clone(), (port.clone(), owner_parent_idx))
            .is_some()
        {
            return None;
        }
        {
            let mut p = port.borrow_mut();
            let shape = p.connectable().shape();
            shape.graph_element().set_identifier(Some(id.as_ref().to_owned()));
            if opt_len > 0 {
                let slice =
                    &mut self.graph.options[opt_start as usize..(opt_start + opt_len) as usize];
                self.setter.apply_slice(
                    slice,
                    OptionScope::Other,
                    shape.graph_element().properties_mut(),
                );
                if self.setter.needs_fallback {
                    return None;
                }
            }
            apply_shape_coords(shape, has_x, x, has_y, y, has_w, w, has_h, h);
        }

        self.graph.ports.push(StreamPort {
            elk: port,
            id,
            has_labels_key,
            options_kind,
            opt_start,
            opt_len,
            labels_start,
            labels_len,
        });
        Some(())
    }

    fn parse_str_array(&mut self) -> Option<(u32, u32)> {
        self.sc.consume(b'[')?;
        let start = self.graph.endpoints.len() as u32;
        self.sc.skip_ws();
        if self.sc.peek() == Some(b']') {
            self.sc.pos += 1;
            return Some((start, 0));
        }
        loop {
            let s = self.sc.parse_str()?;
            self.graph.endpoints.push(s);
            self.sc.skip_ws();
            match self.sc.peek()? {
                b',' => {
                    self.sc.pos += 1;
                }
                b']' => {
                    self.sc.pos += 1;
                    break;
                }
                _ => return None,
            }
        }
        let len = (self.graph.endpoints.len() as u32) - start;
        Some((start, len))
    }

    fn parse_edge(&mut self) -> Option<()> {
        self.sc.skip_ws();
        self.sc.consume(b'{')?;

        let mut seen: u16 = 0;
        let mut id: Option<Cow<'a, str>> = None;
        let mut src_start = 0u32;
        let mut src_len = 0u32;
        let mut tgt_start = 0u32;
        let mut tgt_len = 0u32;
        let mut options_kind = OptionsKeyKind::None;
        let mut opt_start = 0u32;
        let mut opt_len = 0u32;
        let mut has_labels_key = false;
        let mut labels_start = 0u32;
        let mut labels_len = 0u32;

        self.sc.skip_ws();
        if self.sc.peek() == Some(b'}') {
            self.sc.pos += 1;
        } else {
            loop {
                let key = self.sc.parse_str()?;
                self.sc.expect_colon()?;
                match key.as_ref() {
                    "id" => {
                        if (seen & (1 << 0)) != 0 {
                            return None;
                        }
                        seen |= 1 << 0;
                        id = Some(self.sc.parse_str()?);
                    }
                    "sources" => {
                        if (seen & (1 << 1)) != 0 {
                            return None;
                        }
                        seen |= 1 << 1;
                        let (s, l) = self.parse_str_array()?;
                        src_start = s;
                        src_len = l;
                    }
                    "targets" => {
                        if (seen & (1 << 2)) != 0 {
                            return None;
                        }
                        seen |= 1 << 2;
                        let (s, l) = self.parse_str_array()?;
                        tgt_start = s;
                        tgt_len = l;
                    }
                    "layoutOptions" => {
                        if options_kind != OptionsKeyKind::None {
                            return None;
                        }
                        options_kind = OptionsKeyKind::LayoutOptions;
                        let (s, l) = self.parse_options_object()?;
                        opt_start = s;
                        opt_len = l;
                    }
                    "properties" => {
                        if options_kind != OptionsKeyKind::None {
                            return None;
                        }
                        options_kind = OptionsKeyKind::Properties;
                        let (s, l) = self.parse_options_object()?;
                        opt_start = s;
                        opt_len = l;
                    }
                    "labels" => {
                        if has_labels_key {
                            return None;
                        }
                        has_labels_key = true;
                        // Defer ElkLabel creation until Pass 2 when ElkEdgeRef exists.
                        let (s, l) = self.parse_labels_array(None)?;
                        labels_start = s;
                        labels_len = l;
                    }
                    // Pre-authored sections, primitive edges (source/target), container,
                    // junctionPoints, or custom fields fall back cleanly to DOM.
                    _ => return None,
                }
                self.sc.skip_ws();
                match self.sc.peek()? {
                    b',' => {
                        self.sc.pos += 1;
                    }
                    b'}' => {
                        self.sc.pos += 1;
                        break;
                    }
                    _ => return None,
                }
            }
        }

        let id = id?;
        if src_len == 0 || tgt_len == 0 {
            return None;
        }
        self.graph.edges.push(StreamEdge {
            elk: None,
            id,
            has_labels_key,
            options_kind,
            opt_start,
            opt_len,
            src_start,
            src_len,
            tgt_start,
            tgt_len,
            labels_start,
            labels_len,
        });
        Some(())
    }

    fn parse_node(
        &mut self,
        parent: Option<ElkNodeRef>,
        parent_idx: u32,
        depth: usize,
    ) -> Option<u32> {
        if depth > MAX_NESTING_DEPTH {
            return None;
        }
        self.sc.skip_ws();
        self.sc.consume(b'{')?;

        let is_root = parent.is_none();
        let node = ElkGraphUtil::create_node(parent);
        let node_idx = self.graph.nodes.len() as u32;
        self.graph.nodes.push(StreamNode {
            elk: node.clone(),
            id: Cow::Borrowed(""),
            has_children_key: false,
            has_edges_key: false,
            has_labels_key: false,
            has_ports_key: false,
            options_kind: OptionsKeyKind::None,
            opt_start: 0,
            opt_len: 0,
            children_start: 0,
            children_len: 0,
            ports_start: 0,
            ports_len: 0,
            edges_start: 0,
            edges_len: 0,
            labels_start: 0,
            labels_len: 0,
        });

        let mut seen: u16 = 0;
        let mut id: Option<Cow<'a, str>> = None;
        let mut has_x = false;
        let mut has_y = false;
        let mut has_w = false;
        let mut has_h = false;
        let mut x = 0.0;
        let mut y = 0.0;
        let mut w = 0.0;
        let mut h = 0.0;
        let mut options_kind = OptionsKeyKind::None;
        let mut opt_start = 0u32;
        let mut opt_len = 0u32;
        let mut has_children_key = false;
        let mut local_children: Vec<u32> = Vec::new();
        let mut has_ports_key = false;
        let mut ports_start = 0u32;
        let mut ports_len = 0u32;
        let mut has_edges_key = false;
        let mut edges_start = 0u32;
        let mut edges_len = 0u32;
        let mut has_labels_key = false;
        let mut labels_start = 0u32;
        let mut labels_len = 0u32;

        self.sc.skip_ws();
        if self.sc.peek() == Some(b'}') {
            self.sc.pos += 1;
        } else {
            loop {
                let key = self.sc.parse_str()?;
                self.sc.expect_colon()?;
                match key.as_ref() {
                    "id" => {
                        if (seen & (1 << 0)) != 0 {
                            return None;
                        }
                        seen |= 1 << 0;
                        id = Some(self.sc.parse_str()?);
                    }
                    "x" => {
                        if (seen & (1 << 1)) != 0 {
                            return None;
                        }
                        seen |= 1 << 1;
                        has_x = true;
                        x = self.sc.parse_f64()?;
                    }
                    "y" => {
                        if (seen & (1 << 2)) != 0 {
                            return None;
                        }
                        seen |= 1 << 2;
                        has_y = true;
                        y = self.sc.parse_f64()?;
                    }
                    "width" => {
                        if (seen & (1 << 3)) != 0 {
                            return None;
                        }
                        seen |= 1 << 3;
                        has_w = true;
                        w = self.sc.parse_f64()?;
                    }
                    "height" => {
                        if (seen & (1 << 4)) != 0 {
                            return None;
                        }
                        seen |= 1 << 4;
                        has_h = true;
                        h = self.sc.parse_f64()?;
                    }
                    "layoutOptions" => {
                        if options_kind != OptionsKeyKind::None {
                            return None;
                        }
                        options_kind = OptionsKeyKind::LayoutOptions;
                        let (s, l) = self.parse_options_object()?;
                        opt_start = s;
                        opt_len = l;
                    }
                    "properties" => {
                        if options_kind != OptionsKeyKind::None {
                            return None;
                        }
                        options_kind = OptionsKeyKind::Properties;
                        let (s, l) = self.parse_options_object()?;
                        opt_start = s;
                        opt_len = l;
                    }
                    "children" => {
                        if has_children_key {
                            return None;
                        }
                        has_children_key = true;
                        self.sc.consume(b'[')?;
                        self.sc.skip_ws();
                        if self.sc.peek() == Some(b']') {
                            self.sc.pos += 1;
                        } else {
                            loop {
                                let child_idx = ensure_sufficient_stack(|| {
                                    self.parse_node(Some(node.clone()), node_idx, depth + 1)
                                })?;
                                local_children.push(child_idx);
                                self.sc.skip_ws();
                                match self.sc.peek()? {
                                    b',' => {
                                        self.sc.pos += 1;
                                    }
                                    b']' => {
                                        self.sc.pos += 1;
                                        break;
                                    }
                                    _ => return None,
                                }
                            }
                        }
                    }
                    "ports" => {
                        if has_ports_key {
                            return None;
                        }
                        has_ports_key = true;
                        self.sc.consume(b'[')?;
                        ports_start = self.graph.ports.len() as u32;
                        self.sc.skip_ws();
                        if self.sc.peek() == Some(b']') {
                            self.sc.pos += 1;
                        } else {
                            loop {
                                self.parse_port(&node, parent_idx)?;
                                self.sc.skip_ws();
                                match self.sc.peek()? {
                                    b',' => {
                                        self.sc.pos += 1;
                                    }
                                    b']' => {
                                        self.sc.pos += 1;
                                        break;
                                    }
                                    _ => return None,
                                }
                            }
                        }
                        ports_len = (self.graph.ports.len() as u32) - ports_start;
                    }
                    "edges" => {
                        if has_edges_key {
                            return None;
                        }
                        has_edges_key = true;
                        self.sc.consume(b'[')?;
                        edges_start = self.graph.edges.len() as u32;
                        self.sc.skip_ws();
                        if self.sc.peek() == Some(b']') {
                            self.sc.pos += 1;
                        } else {
                            loop {
                                self.parse_edge()?;
                                self.sc.skip_ws();
                                match self.sc.peek()? {
                                    b',' => {
                                        self.sc.pos += 1;
                                    }
                                    b']' => {
                                        self.sc.pos += 1;
                                        break;
                                    }
                                    _ => return None,
                                }
                            }
                        }
                        edges_len = (self.graph.edges.len() as u32) - edges_start;
                    }
                    "labels" => {
                        if has_labels_key {
                            return None;
                        }
                        has_labels_key = true;
                        let (s, l) =
                            self.parse_labels_array(Some(ElkGraphElementRef::Node(node.clone())))?;
                        labels_start = s;
                        labels_len = l;
                    }
                    // `individualSpacings` or custom unknown keys fall back cleanly to DOM.
                    _ => return None,
                }
                self.sc.skip_ws();
                match self.sc.peek()? {
                    b',' => {
                        self.sc.pos += 1;
                    }
                    b'}' => {
                        self.sc.pos += 1;
                        break;
                    }
                    _ => return None,
                }
            }
        }

        let id = id?;
        if self
            .node_id_map
            .insert(id.clone(), (node.clone(), parent_idx))
            .is_some()
        {
            return None;
        }
        {
            let mut n = node.borrow_mut();
            let shape = n.connectable().shape();
            shape.graph_element().set_identifier(Some(id.as_ref().to_owned()));
            if opt_len > 0 {
                let slice =
                    &mut self.graph.options[opt_start as usize..(opt_start + opt_len) as usize];
                self.setter.apply_slice(
                    slice,
                    if is_root {
                        OptionScope::RootNode
                    } else {
                        OptionScope::ChildNode
                    },
                    shape.graph_element().properties_mut(),
                );
                if self.setter.needs_fallback {
                    return None;
                }
            }
            apply_shape_coords(shape, has_x, x, has_y, y, has_w, w, has_h, h);
        }

        let children_start = self.graph.child_indices.len() as u32;
        let children_len = local_children.len() as u32;
        if !local_children.is_empty() {
            self.graph.child_indices.extend_from_slice(&local_children);
        }

        let slot = &mut self.graph.nodes[node_idx as usize];
        slot.id = id;
        slot.has_children_key = has_children_key;
        slot.has_edges_key = has_edges_key;
        slot.has_labels_key = has_labels_key;
        slot.has_ports_key = has_ports_key;
        slot.options_kind = options_kind;
        slot.opt_start = opt_start;
        slot.opt_len = opt_len;
        slot.children_start = children_start;
        slot.children_len = children_len;
        slot.ports_start = ports_start;
        slot.ports_len = ports_len;
        slot.edges_start = edges_start;
        slot.edges_len = edges_len;
        slot.labels_start = labels_start;
        slot.labels_len = labels_len;

        Some(node_idx)
    }

    fn resolve_shape(&self, id: &str) -> Option<(ElkConnectableShapeRef, u32)> {
        if let Some((node, parent_idx)) = self.node_id_map.get(id) {
            return Some((ElkConnectableShapeRef::Node(node.clone()), *parent_idx));
        }
        if let Some((port, owner_parent_idx)) = self.port_id_map.get(id) {
            return Some((ElkConnectableShapeRef::Port(port.clone()), *owner_parent_idx));
        }
        None
    }

    fn attach_edges_dfs(&mut self, node_idx: u32) -> Option<()> {
        let (owner, edges_start, edges_len, children_start, children_len) = {
            let n = &self.graph.nodes[node_idx as usize];
            (
                n.elk.clone(),
                n.edges_start as usize,
                n.edges_len as usize,
                n.children_start as usize,
                n.children_len as usize,
            )
        };

        for e_idx in edges_start..edges_start + edges_len {
            let edge = ElkGraphUtil::create_edge(Some(owner.clone()));
            let (id_str, src_start, src_len, tgt_start, tgt_len, opt_start, opt_len, lbl_start, lbl_len) = {
                let e = &self.graph.edges[e_idx];
                (
                    e.id.as_ref().to_owned(),
                    e.src_start as usize,
                    e.src_len as usize,
                    e.tgt_start as usize,
                    e.tgt_len as usize,
                    e.opt_start as usize,
                    e.opt_len as usize,
                    e.labels_start as usize,
                    e.labels_len as usize,
                )
            };
            edge.borrow_mut().element().set_identifier(Some(id_str));

            let mut first_src_parent = u32::MAX;
            for i in src_start..src_start + src_len {
                let (shape, parent_idx) = self.resolve_shape(self.graph.endpoints[i].as_ref())?;
                if i == src_start {
                    first_src_parent = parent_idx;
                }
                ElkEdge::add_source(&edge, shape);
            }
            let mut first_tgt_parent = u32::MAX;
            for i in tgt_start..tgt_start + tgt_len {
                let (shape, parent_idx) = self.resolve_shape(self.graph.endpoints[i].as_ref())?;
                if i == tgt_start {
                    first_tgt_parent = parent_idx;
                }
                ElkEdge::add_target(&edge, shape);
            }

            if opt_len > 0 {
                let mut e_mut = edge.borrow_mut();
                let slice = &mut self.graph.options[opt_start..opt_start + opt_len];
                self.setter
                    .apply_slice(slice, OptionScope::Edge, e_mut.element().properties_mut());
                if self.setter.needs_fallback {
                    return None;
                }
            }

            for l_idx in lbl_start..lbl_start + lbl_len {
                let lbl = &mut self.graph.labels[l_idx];
                let label = ElkGraphUtil::create_label_with_text(
                    lbl.text.as_deref().unwrap_or("").to_owned(),
                    Some(ElkGraphElementRef::Edge(edge.clone())),
                );
                {
                    let mut l = label.borrow_mut();
                    if let Some(id_s) = lbl.id.as_deref() {
                        l.shape().graph_element().set_identifier(Some(id_s.to_owned()));
                    }
                    if lbl.opt_len > 0 {
                        let os = lbl.opt_start as usize;
                        let oe = os + lbl.opt_len as usize;
                        let slice = &mut self.graph.options[os..oe];
                        self.setter.apply_slice(
                            slice,
                            OptionScope::Other,
                            l.shape().graph_element().properties_mut(),
                        );
                        if self.setter.needs_fallback {
                            return None;
                        }
                    }
                    apply_shape_coords(
                        l.shape(),
                        lbl.has_x,
                        lbl.x,
                        lbl.has_y,
                        lbl.y,
                        lbl.has_w,
                        lbl.w,
                        lbl.has_h,
                        lbl.h,
                    );
                }
                lbl.elk = Some(label);
            }

            // Fast path matching `ElkGraphUtil::find_best_edge_containment`: when a simple 1-to-1
            // edge connects two endpoints sharing the same parent node (non-root), containment is
            // already exact if that parent is `node_idx`, or O(1) reassignment otherwise.
            if src_len == 1
                && tgt_len == 1
                && first_src_parent == first_tgt_parent
                && first_src_parent != u32::MAX
            {
                if first_src_parent != node_idx {
                    let target_container = self.graph.nodes[first_src_parent as usize].elk.clone();
                    ElkEdge::set_containing_node(&edge, Some(target_container));
                }
            } else {
                ElkGraphUtil::update_containment(&edge);
            }
            self.graph.edges[e_idx].elk = Some(edge);
        }

        for ci in children_start..children_start + children_len {
            let child_idx = self.graph.child_indices[ci];
            ensure_sufficient_stack(|| self.attach_edges_dfs(child_idx))?;
        }
        Some(())
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn apply_shape_coords(
    shape: &mut ElkShape,
    has_x: bool,
    x: f64,
    has_y: bool,
    y: f64,
    has_w: bool,
    w: f64,
    has_h: bool,
    h: f64,
) {
    if has_x {
        shape.set_x(double_value_valid(x));
    }
    if has_y {
        shape.set_y(double_value_valid(y));
    }
    if has_w {
        shape.set_width(double_value_valid(w));
    }
    if has_h {
        shape.set_height(double_value_valid(h));
    }
}

fn has_coord_override(props: &MapPropertyHolder) -> bool {
    !props.is_empty()
        && (resolve_property_optional(props, CoreOptions::JSON_SHAPE_COORDS).is_some()
            || resolve_property_optional(props, CoreOptions::JSON_EDGE_COORDS).is_some())
}

impl<'a> StreamGraph<'a> {
    /// Post-layout safety check mirroring `JsonImporter::collect_stream_index`.
    /// Returns `false` if any post-layout condition requires full DOM transfer/compaction.
    fn can_stream_output(&self) -> bool {
        for n in &self.nodes {
            let mut nm = n.elk.borrow_mut();
            let shape = nm.connectable().shape();
            let w = shape.width();
            let h = shape.height();
            let props = shape.graph_element().properties();
            if has_coord_override(props) {
                return false;
            }
            if !self.include_children_hint
                && n.ports_len > 0
                && n.children_len == 1
                && (h - 24.0).abs() <= 1e-9
                && ((w - 24.0).abs() <= 1e-9 || (w - 64.0).abs() <= 1e-9)
            {
                return false;
            }
        }
        for p in &self.ports {
            let mut pm = p.elk.borrow_mut();
            if has_coord_override(pm.connectable().shape().graph_element().properties()) {
                return false;
            }
        }
        for e in &self.edges {
            let Some(edge_ref) = &e.elk else {
                return false;
            };
            let mut em = edge_ref.borrow_mut();
            if em.containing_node().is_none() {
                return false;
            }
            let has_sections = !em.sections().is_empty();
            if has_sections {
                for sec in em.sections().iter() {
                    let sr = sec.borrow();
                    if !sr.incoming_sections().is_empty() || !sr.outgoing_sections().is_empty() {
                        return false;
                    }
                }
            }
            let props = em.element().properties();
            if !props.is_empty()
                && (has_coord_override(props)
                    || props
                        .get_property(CoreOptions::INSIDE_SELF_LOOPS_YO)
                        .unwrap_or(false))
            {
                return false;
            }
        }
        for l in &self.labels {
            let Some(label_ref) = &l.elk else {
                return false;
            };
            let mut lm = label_ref.borrow_mut();
            if has_coord_override(lm.shape().graph_element().properties()) {
                return false;
            }
        }
        true
    }

    fn write_options(
        &self,
        kind: OptionsKeyKind,
        start: u32,
        len: u32,
        first: &mut bool,
        out: &mut Vec<u8>,
    ) {
        let key_bytes: &[u8] = match kind {
            OptionsKeyKind::None => return,
            OptionsKeyKind::LayoutOptions => b"\"layoutOptions\":{",
            OptionsKeyKind::Properties => b"\"properties\":{",
        };
        if !*first {
            out.push(b',');
        }
        *first = false;
        out.extend_from_slice(key_bytes);
        let slice = &self.options[start as usize..(start + len) as usize];
        for (i, (k, v)) in slice.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            write_json_str(out, k);
            out.push(b':');
            v.write_json(out);
        }
        out.push(b'}');
    }

    fn write_labels_field(&self, start: u32, len: u32, first: &mut bool, out: &mut Vec<u8>) {
        if !*first {
            out.push(b',');
        }
        *first = false;
        out.extend_from_slice(b"\"labels\":[");
        let s = start as usize;
        for i in 0..len as usize {
            if i > 0 {
                out.push(b',');
            }
            self.write_label(&self.labels[s + i], out);
        }
        out.push(b']');
    }

    fn write_label(&self, lbl: &StreamLabel<'a>, out: &mut Vec<u8>) {
        // Sorted key order: height < id < layoutOptions < properties < text < width < x < y
        let (x, y, w, h) = {
            let mut l = lbl.elk.as_ref().unwrap().borrow_mut();
            let s = l.shape();
            (s.x(), s.y(), s.width(), s.height())
        };
        out.extend_from_slice(b"{\"height\":");
        write_json_f64(out, h);
        let mut first = false;
        if let Some(id) = &lbl.id {
            out.extend_from_slice(b",\"id\":");
            write_json_str(out, id);
        }
        if lbl.options_kind != OptionsKeyKind::None {
            self.write_options(lbl.options_kind, lbl.opt_start, lbl.opt_len, &mut first, out);
        }
        if let Some(text) = &lbl.text {
            out.extend_from_slice(b",\"text\":");
            write_json_str(out, text);
        }
        out.extend_from_slice(b",\"width\":");
        write_json_f64(out, w);
        out.extend_from_slice(b",\"x\":");
        write_json_f64(out, x);
        out.extend_from_slice(b",\"y\":");
        write_json_f64(out, y);
        out.push(b'}');
    }

    fn write_port(&self, port: &StreamPort<'a>, out: &mut Vec<u8>) {
        // Sorted key order: height < id < labels < layoutOptions < properties < width < x < y
        let (x, y, w, h) = {
            let mut p = port.elk.borrow_mut();
            let s = p.connectable().shape();
            (s.x(), s.y(), s.width(), s.height())
        };
        out.extend_from_slice(b"{\"height\":");
        write_json_f64(out, h);
        out.extend_from_slice(b",\"id\":");
        write_json_str(out, &port.id);
        let mut first = false;
        if port.has_labels_key {
            self.write_labels_field(port.labels_start, port.labels_len, &mut first, out);
        }
        if port.options_kind != OptionsKeyKind::None {
            self.write_options(
                port.options_kind,
                port.opt_start,
                port.opt_len,
                &mut first,
                out,
            );
        }
        out.extend_from_slice(b",\"width\":");
        write_json_f64(out, w);
        out.extend_from_slice(b",\"x\":");
        write_json_f64(out, x);
        out.extend_from_slice(b",\"y\":");
        write_json_f64(out, y);
        out.push(b'}');
    }

    fn write_edge_section(
        edge_id: &str,
        section: &ElkEdgeSectionRef,
        sec_idx: usize,
        out: &mut Vec<u8>,
    ) {
        // Sorted key order:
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
        } else if edge_id
            .bytes()
            .all(|b| b >= 0x20 && b != b'"' && b != b'\\')
        {
            out.push(b'"');
            out.extend_from_slice(edge_id.as_bytes());
            out.extend_from_slice(b"_s");
            write_u64(out, sec_idx as u64);
            out.push(b'"');
        } else {
            let s = format!("{edge_id}_s{sec_idx}");
            write_json_str(out, &s);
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
                if let Some(id) = inc_sec.borrow().identifier() {
                    if wrote {
                        out.push(b',');
                    }
                    write_json_str(out, id);
                    wrote = true;
                }
            }
            out.push(b']');
        }

        if let Some(shape) = incoming_shape.as_ref() {
            write_shape_ref_field(b",\"incomingShape\":", shape, out);
        }

        if !outgoing_sections.is_empty() {
            out.extend_from_slice(b",\"outgoingSections\":[");
            let mut wrote = false;
            for out_sec in &outgoing_sections {
                if let Some(id) = out_sec.borrow().identifier() {
                    if wrote {
                        out.push(b',');
                    }
                    write_json_str(out, id);
                    wrote = true;
                }
            }
            out.push(b']');
        }

        if let Some(shape) = outgoing_shape.as_ref() {
            write_shape_ref_field(b",\"outgoingShape\":", shape, out);
        }

        out.extend_from_slice(b",\"startPoint\":");
        write_point(out, start_x, start_y);
        out.push(b'}');
    }

    fn write_edge(&self, edge: &StreamEdge<'a>, out: &mut Vec<u8>) {
        // Sorted key order:
        // container < id < junctionPoints < labels < layoutOptions < properties < sections < sources < targets
        let edge_ref = edge.elk.as_ref().unwrap();
        let (sections, junction_points, containing_node) = {
            let mut e = edge_ref.borrow_mut();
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
            let jps = if !props.is_empty() && props.has_property(CoreOptions::JUNCTION_POINTS) {
                props.get_property(CoreOptions::JUNCTION_POINTS)
            } else {
                None
            };
            (sections, jps, cn)
        };

        out.push(b'{');
        let mut first = true;

        if let Some(cn) = containing_node.as_ref() {
            let mut cn_mut = cn.borrow_mut();
            if let Some(cn_id) = cn_mut
                .connectable()
                .shape()
                .graph_element()
                .identifier()
            {
                out.extend_from_slice(b"\"container\":");
                write_json_str(out, cn_id);
                first = false;
            }
        }

        if !first {
            out.push(b',');
        }
        first = false;
        out.extend_from_slice(b"\"id\":");
        write_json_str(out, &edge.id);

        if let Some(jps) = junction_points.as_ref() {
            if !jps.is_empty() {
                out.extend_from_slice(b",\"junctionPoints\":[");
                for (i, jp) in jps.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    write_point(out, jp.x, jp.y);
                }
                out.push(b']');
            }
        }

        if edge.has_labels_key {
            self.write_labels_field(edge.labels_start, edge.labels_len, &mut first, out);
        }

        if edge.options_kind != OptionsKeyKind::None {
            self.write_options(
                edge.options_kind,
                edge.opt_start,
                edge.opt_len,
                &mut first,
                out,
            );
        }

        if !sections.is_empty() {
            out.extend_from_slice(b",\"sections\":[");
            for (sec_idx, section) in sections.iter().enumerate() {
                if sec_idx > 0 {
                    out.push(b',');
                }
                Self::write_edge_section(&edge.id, section, sec_idx, out);
            }
            out.push(b']');
        }

        out.extend_from_slice(b",\"sources\":[");
        let ss = edge.src_start as usize;
        for i in 0..edge.src_len as usize {
            if i > 0 {
                out.push(b',');
            }
            write_json_str(out, &self.endpoints[ss + i]);
        }
        out.extend_from_slice(b"],\"targets\":[");
        let ts = edge.tgt_start as usize;
        for i in 0..edge.tgt_len as usize {
            if i > 0 {
                out.push(b',');
            }
            write_json_str(out, &self.endpoints[ts + i]);
        }
        out.extend_from_slice(b"]}");
    }

    fn write_node(&self, node_idx: u32, out: &mut Vec<u8>) {
        // Sorted key order:
        // children < edges < height < id < labels < layoutOptions < ports < properties < width < x < y
        let n = &self.nodes[node_idx as usize];
        let (x, y, w, h) = {
            let mut nm = n.elk.borrow_mut();
            let s = nm.connectable().shape();
            (s.x(), s.y(), s.width(), s.height())
        };

        out.push(b'{');
        let mut first = true;

        if n.has_children_key {
            out.extend_from_slice(b"\"children\":[");
            let cs = n.children_start as usize;
            for i in 0..n.children_len as usize {
                if i > 0 {
                    out.push(b',');
                }
                let child_idx = self.child_indices[cs + i];
                ensure_sufficient_stack(|| self.write_node(child_idx, out));
            }
            out.push(b']');
            first = false;
        }

        if n.has_edges_key {
            if !first {
                out.push(b',');
            }
            first = false;
            out.extend_from_slice(b"\"edges\":[");
            let es = n.edges_start as usize;
            for i in 0..n.edges_len as usize {
                if i > 0 {
                    out.push(b',');
                }
                self.write_edge(&self.edges[es + i], out);
            }
            out.push(b']');
        }

        if !first {
            out.push(b',');
        }
        first = false;
        out.extend_from_slice(b"\"height\":");
        write_json_f64(out, h);
        out.extend_from_slice(b",\"id\":");
        write_json_str(out, &n.id);

        if n.has_labels_key {
            self.write_labels_field(n.labels_start, n.labels_len, &mut first, out);
        }

        if n.options_kind == OptionsKeyKind::LayoutOptions {
            self.write_options(n.options_kind, n.opt_start, n.opt_len, &mut first, out);
        }

        if n.has_ports_key {
            out.extend_from_slice(b",\"ports\":[");
            let ps = n.ports_start as usize;
            for i in 0..n.ports_len as usize {
                if i > 0 {
                    out.push(b',');
                }
                self.write_port(&self.ports[ps + i], out);
            }
            out.push(b']');
        }

        if n.options_kind == OptionsKeyKind::Properties {
            self.write_options(n.options_kind, n.opt_start, n.opt_len, &mut first, out);
        }

        out.extend_from_slice(b",\"width\":");
        write_json_f64(out, w);
        out.extend_from_slice(b",\"x\":");
        write_json_f64(out, x);
        out.extend_from_slice(b",\"y\":");
        write_json_f64(out, y);
        out.push(b'}');
    }
}

#[inline]
fn write_shape_ref_field(prefix: &[u8], shape: &ElkConnectableShapeRef, out: &mut Vec<u8>) {
    match shape {
        ElkConnectableShapeRef::Node(node) => {
            let mut n = node.borrow_mut();
            if let Some(id) = n.connectable().shape().graph_element().identifier() {
                out.extend_from_slice(prefix);
                write_json_str(out, id);
            }
        }
        ElkConnectableShapeRef::Port(port) => {
            let mut p = port.borrow_mut();
            if let Some(id) = p.connectable().shape().graph_element().identifier() {
                out.extend_from_slice(prefix);
                write_json_str(out, id);
            }
        }
    }
}

/// Attempt zero-DOM single-pass streaming JSON import + layout + direct serialization.
///
/// Returns `Ok(true)` when the entire request was handled without constructing `serde_json::Value`,
/// or `Ok(false)` when the caller should transparently fall back to the full DOM path.
pub(crate) fn try_layout_json_streaming_into(
    graph_json: &str,
    out: &mut Vec<u8>,
) -> Result<bool, String> {
    if !serde_json_map_is_sorted() || ElkTrace::global().json_edge_adjust {
        return Ok(false);
    }

    let Some(mut stream_graph) = StreamParser::new(graph_json).parse_root() else {
        return Ok(false);
    };

    let root = stream_graph.nodes[0].elk.clone();
    let mut engine = RecursiveGraphLayoutEngine::new();
    ElkLayered::reset_trace_step_counter();
    if engine.layout_private_graph(&root) == PrivateGraphLayout::RetrySequentially {
        // Restore depth-first exception order without a redundant parallel attempt.
        drop((root, stream_graph));
        let Some(retry_graph) = StreamParser::new(graph_json).parse_root() else {
            return Ok(false);
        };
        let retry_root = retry_graph.nodes[0].elk.clone();
        engine.layout(&retry_root, &mut BasicProgressMonitor::new());
        stream_graph = retry_graph;
    }

    if !stream_graph.can_stream_output() {
        return Ok(false);
    }

    let est_cap = graph_json
        .len()
        .saturating_mul(2)
        .saturating_add(stream_graph.edges.len().saturating_mul(280))
        .max(256);
    out.clear();
    if out.capacity() < est_cap {
        out.reserve(est_cap);
    }
    stream_graph.write_node(0, out);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::eclipse::elk::graph::json::layout_api::{ensure_initialized, layout_value};

    fn dom_layout(input: &str) -> String {
        let val: serde_json::Value = serde_json::from_str(input).unwrap();
        let out = layout_value(val, "{}").unwrap();
        serde_json::to_string(&out).unwrap()
    }

    fn stream_layout(input: &str) -> Option<String> {
        ensure_initialized();
        let mut buf = Vec::new();
        let handled = try_layout_json_streaming_into(input, &mut buf).unwrap();
        if handled {
            Some(String::from_utf8(buf).unwrap())
        } else {
            None
        }
    }

    #[test]
    fn streaming_matches_dom_byte_for_byte_across_standard_graphs() {
        let cases = [
            // Simple flat layered graph with unsorted layoutOptions and numeric/bool option values
            r#"{
                "id": "root",
                "layoutOptions": {
                    "org.eclipse.elk.spacing.nodeNode": 25.5,
                    "org.eclipse.elk.direction": "DOWN",
                    "org.eclipse.elk.separateConnectedComponents": true,
                    "org.eclipse.elk.randomSeed": 1
                },
                "children": [
                    {"id": "n1", "width": 40, "height": 30, "labels": [{"text": "A \"quoted\" \u0042"}]},
                    {"id": "n2", "width": 50, "height": 20, "ports": [{"id": "p1", "width": 5, "height": 5}]}
                ],
                "edges": [
                    {"id": "e1", "sources": ["n1"], "targets": ["p1"], "labels": [{"id": "el1", "text": "edge", "width": 20, "height": 10}]}
                ]
            }"#,
            // Empty arrays preserved + properties alias
            r#"{
                "id": "g",
                "properties": {"elk.algorithm": "layered", "elk.direction": "RIGHT"},
                "children": [{"id": "a", "width": 10, "height": 10, "children": [], "ports": [], "edges": [], "labels": []}],
                "edges": []
            }"#,
            // Hierarchical graph with cross-hierarchy edge (reparented container) and children before edges
            r#"{
                "id": "root",
                "layoutOptions": {"org.eclipse.elk.hierarchyHandling": "INCLUDE_CHILDREN"},
                "children": [
                    {
                        "id": "c1",
                        "children": [{"id": "a", "width": 30, "height": 30}],
                        "edges": []
                    },
                    {
                        "id": "c2",
                        "children": [{"id": "b", "width": 30, "height": 30}]
                    }
                ],
                "edges": [{"id": "cross", "sources": ["a"], "targets": ["b"]}]
            }"#,
            // Leaf 24x24 and 64x24 nodes must stay on streaming path (no false passthrough fallback)
            r#"{
                "id": "root",
                "children": [
                    {"id": "a", "width": 24, "height": 24},
                    {"id": "b", "width": 64, "height": 24}
                ],
                "edges": [{"id": "e1", "sources": ["a"], "targets": ["b"]}]
            }"#,
        ];

        for (idx, input) in cases.iter().enumerate() {
            let expected = dom_layout(input);
            let actual = stream_layout(input)
                .unwrap_or_else(|| panic!("case {idx} should take zero-DOM streaming path"));
            assert_eq!(actual, expected, "byte mismatch on case {idx}");
        }
    }

    #[test]
    fn streaming_falls_back_cleanly_on_non_standard_inputs() {
        let fallbacks = [
            // Uncontained root self-loop edge with label (must match DOM verbatim skip)
            r#"{"id":"root","edges":[{"id":"e","sources":["root"],"targets":["root"],"labels":[{"text":"L"}]}]}"#,
            // Custom unknown field
            r#"{"id":"root","customMeta":{"a":1},"children":[{"id":"n1","width":10,"height":10}]}"#,
            // Numeric ID
            r#"{"id":1,"children":[{"id":2,"width":10,"height":10}]}"#,
            // Duplicate key
            r#"{"id":"root","id":"root2","children":[]}"#,
            // Duplicate option key
            r#"{"id":"root","layoutOptions":{"elk.direction":"RIGHT","elk.direction":"DOWN"},"children":[]}"#,
            // Both layoutOptions and properties
            r#"{"id":"root","layoutOptions":{},"properties":{},"children":[]}"#,
            // Pre-authored sections
            r#"{"id":"root","children":[{"id":"a","width":10,"height":10},{"id":"b","width":10,"height":10}],"edges":[{"id":"e","sources":["a"],"targets":["b"],"sections":[{"id":"s0","startPoint":{"x":0,"y":0},"endPoint":{"x":10,"y":10}}]}]}"#,
            // Coordinate override
            r#"{"id":"root","layoutOptions":{"org.eclipse.elk.json.shapeCoords":"ROOT"},"children":[{"id":"a","width":10,"height":10}]}"#,
            // Inside self loops
            r#"{"id":"root","layoutOptions":{"org.eclipse.elk.insideSelfLoops.activate":true},"children":[{"id":"a","width":10,"height":10}]}"#,
            // Malformed JSON
            r#"{"id":"root", bad}"#,
            // Trailing garbage
            r#"{"id":"root"} trailing"#,
        ];

        for (idx, input) in fallbacks.iter().enumerate() {
            assert!(
                stream_layout(input).is_none(),
                "fallback case {idx} unexpectedly took streaming path"
            );
        }
    }

    #[test]
    fn streaming_elk_alias_fallback_guards_trigger_pre_layout() {
        ensure_initialized();

        // 1. Direct StreamOptionSetter pre-layout check on elk.* aliases
        let cases = [
            (
                OptionScope::ChildNode,
                "elk.insideSelfLoops.activate",
                OptVal::Str(Cow::Borrowed("true")),
            ),
            (
                OptionScope::ChildNode,
                "elk.insideSelfLoops.activate",
                OptVal::Bool(true),
            ),
            (
                OptionScope::Edge,
                "elk.insideSelfLoops.yo",
                OptVal::Str(Cow::Borrowed("true")),
            ),
            (
                OptionScope::Edge,
                "elk.insideSelfLoops.yo",
                OptVal::Bool(true),
            ),
            (
                OptionScope::ChildNode,
                "elk.nodeSize.constraints",
                OptVal::Str(Cow::Borrowed("PORTS PORT_LABELS")),
            ),
            (
                OptionScope::RootNode,
                "elk.json.shapeCoords",
                OptVal::Str(Cow::Borrowed("ROOT")),
            ),
            (
                OptionScope::RootNode,
                "elk.json.edgeCoords",
                OptVal::Str(Cow::Borrowed("ROOT")),
            ),
        ];
        for (scope, key, val) in cases {
            let mut setter = StreamOptionSetter::new();
            let mut props = MapPropertyHolder::new();
            let mut entries = [(Cow::Borrowed(key), val)];
            setter.apply_slice(&mut entries, scope, &mut props);
            assert!(
                setter.needs_fallback,
                "expected pre-layout fallback for {key}"
            );
        }

        // 2. elk.hierarchyHandling sets include_children_hint on RootNode
        let mut setter = StreamOptionSetter::new();
        let mut props = MapPropertyHolder::new();
        let mut entries = [(
            Cow::Borrowed("elk.hierarchyHandling"),
            OptVal::Str(Cow::Borrowed("INCLUDE_CHILDREN")),
        )];
        setter.apply_slice(&mut entries, OptionScope::RootNode, &mut props);
        assert!(!setter.needs_fallback);
        assert!(setter.include_children_hint);

        // 3. End-to-end streaming API rejects elk.* fallback cases
        let end_to_end_fallbacks = [
            r#"{"id":"g","layoutOptions":{"algorithm":"layered"},"children":[{"id":"a","width":140,"height":32}],"edges":[{"id":"e","sources":["a"],"targets":["a"],"layoutOptions":{"elk.insideSelfLoops.yo":"true"}}]}"#,
            r#"{"id":"g","children":[{"id":"a","width":40,"height":40,"layoutOptions":{"elk.insideSelfLoops.activate":true}}]}"#,
            r#"{"id":"g","children":[{"id":"a","width":40,"height":40,"layoutOptions":{"elk.nodeSize.constraints":"PORTS PORT_LABELS"}}]}"#,
        ];
        for (idx, input) in end_to_end_fallbacks.iter().enumerate() {
            assert!(
                stream_layout(input).is_none(),
                "elk.* fallback case {idx} unexpectedly took streaming path"
            );
        }
    }
}
