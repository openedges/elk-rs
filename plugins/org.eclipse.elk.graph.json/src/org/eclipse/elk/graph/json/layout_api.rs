//! Public layout API for WASM and NAPI bindings.
//!
//! Provides the core layout pipeline functions shared by both wasm-bindgen
//! and napi-rs wrappers.

use std::any::Any;
use std::cell::RefCell;
use std::panic::{self, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use org_eclipse_elk_alg_common::org::eclipse::elk::alg::common::compaction::options::PolyominoOptions;
use org_eclipse_elk_alg_disco::org::eclipse::elk::alg::disco::options::disco_meta_data_provider::DisCoMetaDataProvider;
use org_eclipse_elk_alg_disco::org::eclipse::elk::alg::disco::DisCoLayoutProvider;
use org_eclipse_elk_alg_force::org::eclipse::elk::alg::force::force_layout_provider::ForceLayoutProvider;
use org_eclipse_elk_alg_force::org::eclipse::elk::alg::force::options::force_meta_data_provider::ForceMetaDataProvider;
use org_eclipse_elk_alg_force::org::eclipse::elk::alg::force::options::stress_meta_data_provider::StressMetaDataProvider;
use org_eclipse_elk_alg_force::org::eclipse::elk::alg::force::stress::stress_layout_provider::StressLayoutProvider;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::elk_layered::ElkLayered;
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::options::{
    LayeredMetaDataProvider, LayeredOptions,
};
use org_eclipse_elk_alg_layered::org::eclipse::elk::alg::layered::plain_java_initialization::{initialize_plain_java_layout, install_layered_provider};
use org_eclipse_elk_alg_mrtree::org::eclipse::elk::alg::mrtree::options::mrtree_meta_data_provider::MrTreeMetaDataProvider;
use org_eclipse_elk_alg_mrtree::org::eclipse::elk::alg::mrtree::tree_layout_provider::TreeLayoutProvider;
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::options::radial_meta_data_provider::RadialMetaDataProvider;
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::radial_layout_provider::RadialLayoutProvider;
use org_eclipse_elk_alg_rectpacking::org::eclipse::elk::alg::rectpacking::options::rect_packing_meta_data_provider::RectPackingMetaDataProvider;
use org_eclipse_elk_alg_rectpacking::org::eclipse::elk::alg::rectpacking::rect_packing_layout_provider::RectPackingLayoutProvider;
use org_eclipse_elk_alg_spore::org::eclipse::elk::alg::spore::options::spore_meta_data_provider::SporeMetaDataProvider;
use org_eclipse_elk_alg_spore::org::eclipse::elk::alg::spore::overlap_removal_layout_provider::OverlapRemovalLayoutProvider;
use org_eclipse_elk_alg_spore::org::eclipse::elk::alg::spore::shrink_tree_layout_provider::ShrinkTreeLayoutProvider;
use org_eclipse_elk_alg_topdownpacking::org::eclipse::elk::alg::topdownpacking::options::TopdownpackingMetaDataProvider;
use org_eclipse_elk_alg_topdownpacking::org::eclipse::elk::alg::topdownpacking::TopdownpackingLayoutProvider;
use org_eclipse_elk_alg_vertiflex::org::eclipse::elk::alg::vertiflex::options::vertiflex_meta_data_provider::VertiFlexMetaDataProvider;
use org_eclipse_elk_alg_vertiflex::org::eclipse::elk::alg::vertiflex::vertiflex_layout_provider::VertiFlexLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::abstract_layout_provider::AbstractLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::graph_layout_engine::IGraphLayoutEngine;
use org_eclipse_elk_core::org::eclipse::elk::core::recursive_graph_layout_engine::{
    PrivateGraphLayout, RecursiveGraphLayoutEngine,
};
use org_eclipse_elk_core::org::eclipse::elk::core::util::{
    AlgorithmFactory, BasicProgressMonitor, InstancePool,
};
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::GraphFeature;

use crate::org::eclipse::elk::graph::json::json_importer::write_json_value_js;
use crate::org::eclipse::elk::graph::json::JsonImporter;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::{
    ensure_layout_stack, ensure_sufficient_stack, run_on_new_stack,
};

fn provider_pool<F>(creator: F) -> Arc<InstancePool<Box<dyn AbstractLayoutProvider>>>
where
    F: Fn() -> Box<dyn AbstractLayoutProvider> + Send + Sync + 'static,
{
    Arc::new(InstancePool::new(Box::new(AlgorithmFactory::new(creator))))
}

/// Initialize all layout algorithms and metadata providers.
/// Safe to call multiple times; initialization happens only once.
pub fn ensure_initialized() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        initialize_plain_java_layout();

        // The providers that Java finds through `ServiceLoader` (the
        // `META-INF/services/org.eclipse.elk.core.data.ILayoutMetaDataProvider` file of each
        // plug-in). `PolyominoOptions` is the one of `org.eclipse.elk.alg.common`: DisCo reads
        // its options, so it comes before `DisCoMetaDataProvider`.
        let service = LayoutMetaDataService::get_instance();
        service.register_layout_meta_data_provider(&LayeredMetaDataProvider);
        service.register_layout_meta_data_provider(&PolyominoOptions);
        service.register_layout_meta_data_provider(&DisCoMetaDataProvider);
        service.register_layout_meta_data_provider(&ForceMetaDataProvider);
        service.register_layout_meta_data_provider(&MrTreeMetaDataProvider);
        service.register_layout_meta_data_provider(&RadialMetaDataProvider);
        service.register_layout_meta_data_provider(&RectPackingMetaDataProvider);
        service.register_layout_meta_data_provider(&SporeMetaDataProvider);
        service.register_layout_meta_data_provider(&StressMetaDataProvider);
        service.register_layout_meta_data_provider(&TopdownpackingMetaDataProvider);
        service.register_layout_meta_data_provider(&VertiFlexMetaDataProvider);

        install_layered_provider(service);
        service.override_algorithm_provider_pool(
            "org.eclipse.elk.disco",
            provider_pool(|| Box::new(DisCoLayoutProvider::new())),
        );
        service.override_algorithm_provider_pool(
            "org.eclipse.elk.force",
            provider_pool(|| Box::new(ForceLayoutProvider::new())),
        );
        service.override_algorithm_provider_pool(
            "org.eclipse.elk.stress",
            provider_pool(|| Box::new(StressLayoutProvider::new())),
        );
        service.override_algorithm_provider_pool(
            "org.eclipse.elk.mrtree",
            provider_pool(|| Box::new(TreeLayoutProvider::new())),
        );
        service.override_algorithm_provider_pool(
            "org.eclipse.elk.radial",
            provider_pool(|| Box::new(RadialLayoutProvider::new())),
        );
        service.override_algorithm_provider_pool(
            "org.eclipse.elk.rectpacking",
            provider_pool(|| Box::new(RectPackingLayoutProvider::new())),
        );
        service.override_algorithm_provider_pool(
            "org.eclipse.elk.sporeOverlap",
            provider_pool(|| Box::new(OverlapRemovalLayoutProvider::new())),
        );
        service.override_algorithm_provider_pool(
            "org.eclipse.elk.sporeCompaction",
            provider_pool(|| Box::new(ShrinkTreeLayoutProvider::new())),
        );
        service.override_algorithm_provider_pool(
            "org.eclipse.elk.topdownpacking",
            provider_pool(|| Box::new(TopdownpackingLayoutProvider::new())),
        );
        service.override_algorithm_provider_pool(
            "org.eclipse.elk.vertiflex",
            provider_pool(|| Box::new(VertiFlexLayoutProvider::new())),
        );
    });
}

fn panic_payload_to_string(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        return (*message).to_string();
    }
    if let Some(message) = payload.downcast_ref::<String>() {
        return message.clone();
    }
    "unknown panic payload".to_string()
}

/// One immutable set of JSON defaults per invocation. Canonical lookup results
/// are cached separately; no option values are cloned until result transfer.
#[derive(Default)]
pub(crate) struct GlobalOptions {
    values: Map<String, Value>,
    canonical_ids: RefCell<FxHashMap<String, String>>,
    /// The key of `values` that sets `considerModelOrder.groupModelOrder.crossingMinimizationId`.
    crossing_minimization_group_id_key: Option<String>,
}

impl GlobalOptions {
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub(crate) fn parse(options_json: &str) -> Result<Self, String> {
        if options_json.is_empty() || options_json == "{}" {
            return Ok(Self::default());
        }
        let global: Value = serde_json::from_str(options_json)
            .map_err(|e| format!("Failed to parse options JSON: {e}"))?;
        let mut canonical_ids = FxHashMap::default();
        let mut seen = FxHashSet::default();
        let mut values = Map::new();
        let mut crossing_minimization_group_id_key = None;
        let group_id = LayeredOptions::GROUP_MODEL_ORDER_CROSSING_MINIMIZATION_ID.id();
        if let Value::Object(options) = global {
            for (key, value) in options {
                let canonical = canonical_option_id(&mut canonical_ids, &key);
                let is_group_id = canonical == group_id;
                if seen.insert(canonical) {
                    if is_group_id {
                        crossing_minimization_group_id_key = Some(key.clone());
                    }
                    values.insert(key, value);
                }
            }
        }
        Ok(Self {
            values,
            canonical_ids: RefCell::new(canonical_ids),
            crossing_minimization_group_id_key,
        })
    }

    /// Whether `key` is the default that sets the crossing minimization group id.
    pub(crate) fn is_crossing_minimization_group_id(&self, key: &str) -> bool {
        self.crossing_minimization_group_id_key.as_deref() == Some(key)
    }

    /// Calls `visit` with every option of the element: its own ones and the defaults that it
    /// does not set itself. The third argument tells that the value is a default.
    pub(crate) fn visit_effective<E>(
        &self,
        element: &Map<String, Value>,
        mut visit: impl FnMut(&str, &Value, bool) -> Result<(), E>,
    ) -> Result<(), E> {
        let selected = element
            .get("layoutOptions")
            .or_else(|| element.get("properties"));
        // A present non-object field blocks merging, even if the importer can
        // fall back from malformed layoutOptions to an authored properties map.
        if self.values.is_empty() || selected.is_some_and(|value| !value.is_object()) {
            if let Some(options) = element
                .get("layoutOptions")
                .and_then(Value::as_object)
                .or_else(|| element.get("properties").and_then(Value::as_object))
            {
                for (key, value) in options {
                    visit(key, value, false)?;
                }
            }
            return Ok(());
        }
        let authored = selected.and_then(Value::as_object);
        let mut ids = self.canonical_ids.borrow_mut();
        let mut existing = FxHashSet::default();
        // Retain only temporary keys, not cloned JSON values. Using serde's
        // own Map preserves both sorted and preserve_order iteration semantics.
        let mut keys = Map::new();
        if let Some(authored) = authored {
            for key in authored.keys() {
                existing.insert(canonical_option_id(&mut ids, key));
                keys.insert(key.clone(), Value::Null);
            }
        }
        for key in self.values.keys() {
            if !existing.contains(&canonical_option_id(&mut ids, key)) {
                keys.insert(key.clone(), Value::Null);
            }
        }
        drop(ids);
        for key in keys.keys() {
            match authored.and_then(|options| options.get(key)) {
                Some(value) => visit(key, value, false)?,
                None => visit(key, &self.values[key], true)?,
            }
        }
        Ok(())
    }

    pub(crate) fn materialize(&self, root: &mut Value) {
        if self.values.is_empty() {
            return;
        }
        let mut ids = self.canonical_ids.borrow_mut();
        let resolved: Vec<_> = self
            .values
            .iter()
            .map(|(key, value)| (key.as_str(), value, canonical_option_id(&mut ids, key)))
            .collect();
        apply_global_options_recursive(root, &resolved, &mut ids);
    }
}

/// Merge global layout options into every element of the graph JSON as defaults.
///
/// Global options are applied recursively to the root and all descendant
/// elements (children, edges, ports, labels). For each element, a global
/// option is only added if no existing option with the same canonical ID
/// is already present. This correctly handles option name aliases
/// (e.g. `elk.direction` vs `org.eclipse.elk.direction`) by resolving
/// all keys to canonical IDs via the LayoutMetaDataService.
#[cfg(test)]
fn merge_global_options(root_value: &mut Value, options_json: &str) -> Result<(), String> {
    if options_json.is_empty() {
        return Ok(());
    }

    let global: Value = serde_json::from_str(options_json)
        .map_err(|e| format!("Failed to parse options JSON: {e}"))?;
    let Some(global_opts) = global.as_object() else {
        return Ok(());
    };
    if global_opts.is_empty() {
        return Ok(());
    }

    // Resolve each distinct spelling once per merge, rather than cloning the
    // full metadata (including dependencies) for every port, edge and node.
    let mut canonical_ids = FxHashMap::default();
    let mut seen = FxHashSet::default();
    let resolved: Vec<_> = global_opts
        .iter()
        .filter_map(|(key, value)| {
            let canonical = canonical_option_id(&mut canonical_ids, key);
            seen.insert(canonical.clone())
                .then_some((key.as_str(), value, canonical))
        })
        .collect();
    apply_global_options_recursive(root_value, &resolved, &mut canonical_ids);
    Ok(())
}

fn canonical_option_id(ids: &mut FxHashMap<String, String>, key: &str) -> String {
    if let Some(canonical) = ids.get(key) {
        return canonical.clone();
    }
    let canonical = LayoutMetaDataService::get_instance()
        .get_option_data_by_suffix(key)
        .map(|option| option.id().to_owned())
        .unwrap_or_else(|| key.to_owned());
    ids.insert(key.to_owned(), canonical.clone());
    canonical
}

/// Recursively apply global layout options to an element and all its
/// descendants (children, edges, ports, labels).
fn apply_global_options_recursive(
    element: &mut Value,
    global_opts: &[(&str, &Value, String)],
    canonical_ids: &mut FxHashMap<String, String>,
) {
    if !element.is_object() {
        return;
    }

    // Step 1: merge global options into this element's layoutOptions/properties
    {
        let obj = element.as_object_mut().unwrap();
        let field = if obj.contains_key("layoutOptions") {
            "layoutOptions"
        } else if obj.contains_key("properties") {
            "properties"
        } else {
            "layoutOptions"
        };

        let mut existing_canonical_ids = FxHashSet::default();
        if let Some(Value::Object(existing)) = obj.get(field) {
            for key in existing.keys() {
                existing_canonical_ids.insert(canonical_option_id(canonical_ids, key));
            }
        }

        let layout_options = obj
            .entry(field)
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(lo) = layout_options.as_object_mut() {
            for (key, value, canonical) in global_opts {
                if !existing_canonical_ids.contains(canonical) {
                    lo.insert((*key).to_owned(), (*value).clone());
                    // Global aliases were deduplicated before this walk;
                    // only authored options need membership storage here.
                }
            }
        }
    }

    // Step 2: recurse into sub-elements (children, edges, ports, labels)
    for arr_key in &["children", "edges", "ports", "labels"] {
        if let Some(arr) = element.get_mut(*arr_key) {
            if let Some(items) = arr.as_array_mut() {
                for item in items {
                    ensure_sufficient_stack(|| {
                        apply_global_options_recursive(item, global_opts, canonical_ids)
                    });
                }
            }
        }
    }
}

#[cfg(test)]
fn reference_merge_global_options(
    root_value: &mut Value,
    options_json: &str,
) -> Result<(), String> {
    if options_json.is_empty() {
        return Ok(());
    }

    let global: Value = serde_json::from_str(options_json)
        .map_err(|e| format!("Failed to parse options JSON: {e}"))?;
    let Some(global_opts) = global.as_object() else {
        return Ok(());
    };
    if global_opts.is_empty() {
        return Ok(());
    }

    reference_apply_global_options_recursive(root_value, global_opts);
    Ok(())
}

/// Recursively apply global layout options to an element and all its
/// descendants (children, edges, ports, labels).
#[cfg(test)]
fn reference_apply_global_options_recursive(element: &mut Value, global_opts: &Map<String, Value>) {
    if !element.is_object() {
        return;
    }

    // Step 1: merge global options into this element's layoutOptions/properties
    {
        let obj = element.as_object_mut().unwrap();
        let field = if obj.contains_key("layoutOptions") {
            "layoutOptions"
        } else if obj.contains_key("properties") {
            "properties"
        } else {
            "layoutOptions"
        };

        let service = LayoutMetaDataService::get_instance();
        let mut existing_canonical_ids = std::collections::HashSet::new();
        if let Some(Value::Object(existing)) = obj.get(field) {
            for key in existing.keys() {
                if let Some(opt) = service.get_option_data_by_suffix(key) {
                    existing_canonical_ids.insert(opt.id().to_string());
                } else {
                    existing_canonical_ids.insert(key.clone());
                }
            }
        }

        let layout_options = obj
            .entry(field)
            .or_insert_with(|| Value::Object(Map::new()));
        if let Some(lo) = layout_options.as_object_mut() {
            for (key, value) in global_opts {
                let canonical = service
                    .get_option_data_by_suffix(key)
                    .map(|opt| opt.id().to_string())
                    .unwrap_or_else(|| key.clone());
                if !existing_canonical_ids.contains(&canonical) {
                    lo.insert(key.clone(), value.clone());
                    existing_canonical_ids.insert(canonical);
                }
            }
        }
    }

    // Step 2: recurse into sub-elements (children, edges, ports, labels)
    for arr_key in &["children", "edges", "ports", "labels"] {
        if let Some(arr) = element.get_mut(*arr_key) {
            if let Some(items) = arr.as_array_mut() {
                for item in items {
                    ensure_sufficient_stack(|| {
                        reference_apply_global_options_recursive(item, global_opts)
                    });
                }
            }
        }
    }
}

fn layout_imported_graph(
    shared: &Rc<RefCell<Value>>,
    defaults: &Rc<GlobalOptions>,
) -> Result<(JsonImporter, org_eclipse_elk_graph::org::eclipse::elk::graph::ElkNodeRef), String> {
    let import = || {
        let mut importer = JsonImporter::new();
        let root = importer
            .transform_shared_with_defaults(shared.clone(), defaults.clone())
            .map_err(|err| err.to_string())?;
        importer.release_import_scratch();
        Ok::<_, String>((importer, root))
    };
    let (importer, root) = import()?;
    let mut engine = RecursiveGraphLayoutEngine::new();
    ElkLayered::reset_trace_step_counter();
    if engine.layout_private_graph(&root) != PrivateGraphLayout::RetrySequentially {
        return Ok((importer, root));
    }
    // Restore depth-first exception order when multiple branches are invalid.
    drop((importer, root));
    let (importer, root) = import()?;
    engine.layout(&root, &mut BasicProgressMonitor::new());
    Ok((importer, root))
}

/// Run ELK layout on a JSON graph, returning the laid-out graph as JSON.
///
/// - `graph_json`: ELK graph in JSON format (same as elkjs input)
/// - `options_json`: global layout options as JSON object (merged as defaults)
///
/// Returns the laid-out graph JSON string, or an error message.
pub fn layout_json(graph_json: &str, options_json: &str) -> Result<String, String> {
    let mut out = Vec::new();
    layout_json_into(graph_json, options_json, &mut out)?;
    Ok(String::from_utf8(out).expect("layout_json outputs valid UTF-8"))
}

/// Returns true when `options_json` is empty or an empty JSON object `{}` with optional JSON whitespace.
#[inline]
fn is_empty_options_json(options_json: &str) -> bool {
    if options_json.is_empty() || options_json == "{}" {
        return true;
    }
    let trimmed = options_json.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n'));
    let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
        return false;
    };
    inner
        .bytes()
        .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
}

/// Run ELK layout on a JSON graph, streaming UTF-8 output directly into `out`.
///
/// Reuses `out`'s existing allocation across calls (used by WASM linear-memory I/O).
pub fn layout_json_into(
    graph_json: &str,
    options_json: &str,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    ensure_initialized();
    out.clear();
    catch_layout(|| {
        if is_empty_options_json(options_json)
            && super::stream_json::try_layout_json_streaming_into(graph_json, out)?
        {
            return Ok(());
        }

        let input_value: Value = match serde_json::from_str(graph_json) {
            Ok(value) => value,
            Err(err) if err.to_string().starts_with("recursion limit exceeded") => {
                return layout_deeply_nested_json_into(graph_json, options_json, out);
            }
            Err(err) => return Err(format!("Failed to parse graph JSON: {err}")),
        };
        layout_json_value_into(input_value, graph_json.len(), options_json, out)
    })
}

/// The DOM path of [`layout_json_into`], for a graph read from `input_len` bytes of JSON.
fn layout_json_value_into(
    input_value: Value,
    input_len: usize,
    options_json: &str,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let defaults = Rc::new(GlobalOptions::parse(options_json)?);
    let shared = Rc::new(RefCell::new(input_value));
    let (mut importer, root) = layout_imported_graph(&shared, &defaults)?;

    if defaults.is_empty()
        && importer
            .try_transfer_and_serialize_into(&root, input_len, out)
            .map_err(|err| format!("{err}"))?
    {
        return Ok(());
    }

    defaults.materialize(&mut shared.borrow_mut());
    importer
        .transfer_layout(&root)
        .map_err(|err| format!("{err}"))?;
    let output = std::mem::take(&mut *shared.borrow_mut());
    let est = input_len.saturating_mul(2).max(256);
    if out.capacity() < est {
        out.reserve(est);
    }
    write_json_value_js(&mut *out, &output)
        .map_err(|err| format!("Failed to serialize JSON: {err}"))?;
    Ok(())
}

/// Nesting levels of JSON objects and arrays that a graph may have. A level of the hierarchy of a
/// graph is two of them (a node and its `children`). ELK Java and elkjs read the graph recursively
/// and fail much earlier.
const MAX_JSON_NESTING: usize = 100_000;

/// Stack for each nesting level of the JSON values, whose reading, writing, copying and dropping
/// recurse once per level. The whole path used about 2.5 KiB a level in a debug build and 0.45 KiB
/// in a release build (a hierarchy of 2,000 and 10,000 levels). Not more than needed: on Windows
/// the stack of a new segment (a fiber) is committed memory.
const STACK_PER_JSON_NESTING: usize = if cfg!(debug_assertions) {
    4 * 1024
} else {
    1024
};

/// Stack of the DOM path besides the nesting of the JSON values. Its walks over the graph continue
/// on further segments when they run short (`ensure_sufficient_stack`).
const STACK_FOR_DEEP_JSON_BASE: usize = 1024 * 1024;

/// The DOM path for a graph nested deeper than the 128 levels that `serde_json` reads by default
/// (about 63 levels of hierarchy), which ELK Java and elkjs read: the graph is read without that
/// limit, and the whole path, whose JSON values recurse once per level, runs on one stack segment
/// sized for the depth. The streaming path reads any depth itself; this is for global options and
/// for the graphs that the streaming path leaves to the DOM path.
fn layout_deeply_nested_json_into(
    graph_json: &str,
    options_json: &str,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let nesting = json_nesting_depth(graph_json.as_bytes());
    if nesting > MAX_JSON_NESTING {
        return Err(format!(
            "Failed to parse graph JSON: nested {nesting} levels deep, more than {MAX_JSON_NESTING}"
        ));
    }
    let stack = STACK_FOR_DEEP_JSON_BASE + nesting * STACK_PER_JSON_NESTING;
    run_on_new_stack(stack, || {
        let mut deserializer = serde_json::Deserializer::from_str(graph_json);
        deserializer.disable_recursion_limit();
        let input_value = Value::deserialize(&mut deserializer)
            .and_then(|value| deserializer.end().map(|()| value))
            .map_err(|err| format!("Failed to parse graph JSON: {err}"))?;
        layout_json_value_into(input_value, graph_json.len(), options_json, out)
    })
}

/// The deepest nesting of JSON objects and arrays in `json`.
fn json_nesting_depth(json: &[u8]) -> usize {
    let (mut depth, mut deepest) = (0usize, 0usize);
    let (mut in_string, mut escaped) = (false, false);
    for &byte in json {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// The same pipeline for callers that already own JSON values. Layout options,
/// importer traversal, engine phases and panic translation match layout_json.
pub fn layout_value(input_value: Value, options_json: &str) -> Result<Value, String> {
    ensure_initialized();

    catch_layout(|| {
        let defaults = Rc::new(GlobalOptions::parse(options_json)?);
        let shared = Rc::new(RefCell::new(input_value));
        let (mut importer, root) = layout_imported_graph(&shared, &defaults)?;

        // Transfer reads some raw option spellings as well as preserving the
        // complete input JSON. Restore exactly the old merged representation,
        // after the layered working graphs have been released by the provider.
        defaults.materialize(&mut shared.borrow_mut());
        importer
            .transfer_layout(&root)
            .map_err(|err| format!("{err}"))?;

        // Transfer is complete. Importer/graph teardown does not read this
        // JSON again; take the owned value without cloning its property maps.
        let output = std::mem::take(&mut *shared.borrow_mut());
        Ok(output)
    })
}

pub(crate) fn catch_layout<T>(operation: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    // Outside the new stack segment, so that a failure to allocate it is caught as well.
    let result = panic::catch_unwind(AssertUnwindSafe(|| ensure_layout_stack(operation)));
    match result {
        Ok(inner) => inner,
        Err(payload) => {
            let msg = panic_payload_to_string(&*payload);
            // If the panic message already contains an ELK exception class name,
            // pass it through; otherwise wrap with UnsupportedConfigurationException
            // (matching Java ELK's RecursiveGraphLayoutEngine behavior).
            if msg.contains("org.eclipse.elk.core.") {
                Err(msg)
            } else {
                Err(format!(
                    "org.eclipse.elk.core.UnsupportedConfigurationException: {msg}"
                ))
            }
        }
    }
}

fn graph_feature_name(feature: &GraphFeature) -> &'static str {
    match feature {
        GraphFeature::SelfLoops => "SELF_LOOPS",
        GraphFeature::InsideSelfLoops => "INSIDE_SELF_LOOPS",
        GraphFeature::MultiEdges => "MULTI_EDGES",
        GraphFeature::EdgeLabels => "EDGE_LABELS",
        GraphFeature::Ports => "PORTS",
        GraphFeature::Compound => "COMPOUND",
        GraphFeature::Clusters => "CLUSTERS",
        GraphFeature::Disconnected => "DISCONNECTED",
    }
}

fn option_type_name(
    t: org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutOptionType,
) -> &'static str {
    use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutOptionType;
    match t {
        LayoutOptionType::Undefined => "UNDEFINED",
        LayoutOptionType::Boolean => "BOOLEAN",
        LayoutOptionType::Int => "INT",
        LayoutOptionType::String => "STRING",
        LayoutOptionType::Double => "DOUBLE",
        LayoutOptionType::Enum => "ENUM",
        LayoutOptionType::EnumSet => "ENUMSET",
        LayoutOptionType::Object => "OBJECT",
    }
}

fn option_target_name(
    t: &org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutOptionTarget,
) -> &'static str {
    use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutOptionTarget;
    match t {
        LayoutOptionTarget::Parents => "PARENTS",
        LayoutOptionTarget::Nodes => "NODES",
        LayoutOptionTarget::Edges => "EDGES",
        LayoutOptionTarget::Ports => "PORTS",
        LayoutOptionTarget::Labels => "LABELS",
    }
}

/// Return all registered layout algorithms as a JSON array.
pub fn known_layout_algorithms() -> Result<String, String> {
    ensure_initialized();

    let service = LayoutMetaDataService::get_instance();
    let algorithms = service.get_algorithm_data_list();

    let result: Vec<Value> = algorithms
        .iter()
        .map(|alg| {
            let known_options: Vec<Value> = alg
                .known_option_ids()
                .map(|id| Value::String(id.clone()))
                .collect();
            let supported_features: Vec<Value> = alg
                .supported_features()
                .iter()
                .map(|f| Value::String(graph_feature_name(f).to_string()))
                .collect();
            json!({
                "id": alg.id(),
                "name": alg.name(),
                "description": alg.description(),
                "category": alg.category_id().unwrap_or(""),
                "knownOptions": known_options,
                "supportedFeatures": supported_features,
            })
        })
        .collect();

    serde_json::to_string(&result).map_err(|e| format!("Failed to serialize algorithms: {e}"))
}

/// Return all registered layout options as a JSON array.
pub fn known_layout_options() -> Result<String, String> {
    ensure_initialized();

    let service = LayoutMetaDataService::get_instance();
    let options = service.get_option_data_list();

    let result: Vec<Value> = options
        .iter()
        .map(|opt| {
            let targets: Vec<Value> = opt
                .targets()
                .iter()
                .map(|t| Value::String(option_target_name(t).to_string()))
                .collect();
            json!({
                "id": opt.id(),
                "name": opt.name(),
                "description": opt.description(),
                "group": opt.group(),
                "type": option_type_name(opt.option_type()),
                "targets": targets,
            })
        })
        .collect();

    serde_json::to_string(&result).map_err(|e| format!("Failed to serialize options: {e}"))
}

/// Return all registered layout categories as a JSON array.
pub fn known_layout_categories() -> Result<String, String> {
    ensure_initialized();

    let service = LayoutMetaDataService::get_instance();
    let categories = service.get_category_data_list();

    let result: Vec<Value> = categories
        .iter()
        .map(|cat| {
            let known_layouters: Vec<Value> = cat
                .layouters()
                .iter()
                .map(|l| Value::String(l.id().to_string()))
                .collect();
            json!({
                "id": cat.id(),
                "name": cat.name(),
                "description": cat.description(),
                "knownLayouters": known_layouters,
            })
        })
        .collect();

    serde_json::to_string(&result).map_err(|e| format!("Failed to serialize categories: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_nesting_depth_skips_strings() {
        assert_eq!(json_nesting_depth(br#"{}"#), 1);
        assert_eq!(json_nesting_depth(br#"[{"x":[1,[2]]},{}]"#), 4);
        assert_eq!(json_nesting_depth(br#"{"a":"[[{{","b":"\"[["}"#), 1);
        assert_eq!(json_nesting_depth(br#""[[" "#), 0);
    }

    #[test]
    fn the_deeply_nested_path_lays_out_like_the_dom_path() {
        // The same graph through both paths: global options keep it off the streaming path.
        let graph = json!({"id":"root","children":[
            {"id":"p","children":[{"id":"a","width":10,"height":10},{"id":"b","width":10,"height":10}],
             "edges":[{"id":"e","sources":["a"],"targets":["b"]}]},
            {"id":"c","width":10,"height":10}],
            "edges":[{"id":"f","sources":["p"],"targets":["c"]}]})
        .to_string();
        for options in [
            r#"{"elk.direction":"DOWN"}"#,
            r#"{"elk.algorithm":"mrtree"}"#,
        ] {
            let mut expected = Vec::new();
            layout_json_into(&graph, options, &mut expected).unwrap();
            let mut actual = Vec::new();
            catch_layout(|| layout_deeply_nested_json_into(&graph, options, &mut actual)).unwrap();
            assert_eq!(
                String::from_utf8(actual),
                String::from_utf8(expected),
                "{options}"
            );
        }
    }

    #[test]
    fn a_graph_nested_too_deeply_is_reported() {
        let graph = format!(
            "{}{}",
            "[".repeat(MAX_JSON_NESTING + 1),
            "]".repeat(MAX_JSON_NESTING + 1)
        );
        let error = layout_json(&graph, r#"{"elk.direction":"DOWN"}"#).unwrap_err();
        assert!(error.contains("more than 100000"), "{error}");
    }

    // These tests assert which execution path a single isolated invocation took.
    // Other simultaneous callers may legitimately exhaust its helper budget.
    static HIERARCHY_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn sibling_graph() -> Value {
        sibling_graph_with_size(36)
    }

    fn sibling_graph_with_size(nodes_per_branch: usize) -> Value {
        let mut branches = Vec::new();
        for i in 0..4 {
            let children: Vec<_> = (0..nodes_per_branch).map(|j|
                json!({"id": format!("n{i}-{j}"), "width": 24, "height": 15})
            ).collect();
            let mut edges: Vec<_> = (1..nodes_per_branch).map(|j| json!({
                "id": format!("e{i}-{j}"), "sources": [format!("n{i}-{}", j-1)],
                "targets": [format!("n{i}-{j}")]
            })).collect();
            edges.push(json!({"id":format!("in{i}"),"sources":[format!("p{i}")],
                "targets":[format!("n{i}-0")]}));
            branches.push(json!({"id":format!("b{i}"), "children":children,"edges":edges,
                "ports":[{"id":format!("p{i}"),"width":4,"height":6}]}));
        }
        json!({"id":"root", "children":branches,
            "edges":[{"id":"external","sources":["p0"],"targets":["p1"]}]})
    }

    fn private_graph_outcome(input: &Value) -> PrivateGraphLayout {
        ensure_initialized();
        let mut importer = JsonImporter::new();
        let root = importer.transform(input.clone()).unwrap();
        RecursiveGraphLayoutEngine::new().layout_private_graph(&root)
    }

    fn hierarchy_workers_available() -> bool {
        !cfg!(target_arch = "wasm32")
            && std::thread::available_parallelism().map_or(1, usize::from) > 1
            && !std::env::vars_os().any(|(name, _)| {
                let name = name.to_string_lossy();
                name.starts_with("ELK_TRACE") || name.starts_with("ELK_DEBUG")
                    || name == "ELK_RANDOM_TRACE" || name == "CROSSMIN_RANDOM_TRACE"
            })
    }

    #[test]
    fn independent_siblings_match_recursive_layout_and_keep_global_options() {
        let _exclusive = HIERARCHY_TEST.lock().unwrap();
        let graph = sibling_graph();
        let expected_path = if hierarchy_workers_available() {
            PrivateGraphLayout::Parallel
        } else {
            PrivateGraphLayout::Sequential
        };
        assert_eq!(private_graph_outcome(&graph), expected_path);
        let options = r#"{"elk.direction":"DOWN","elk.spacing.nodeNode":25}"#;
        let expected = eager_layout(graph.clone(), options).unwrap();
        assert_eq!(layout_value(graph.clone(), options).unwrap(), expected);
        assert_eq!(layout_json(&graph.to_string(), options).unwrap(), expected.to_string());
    }

    #[test]
    fn port_heavy_siblings_can_use_workers_below_the_node_threshold() {
        let _exclusive = HIERARCHY_TEST.lock().unwrap();
        let mut graph = sibling_graph_with_size(22);
        assert_eq!(private_graph_outcome(&graph), PrivateGraphLayout::Sequential);

        for branch in graph["children"].as_array_mut().unwrap() {
            for node in branch["children"].as_array_mut().unwrap() {
                let id = node["id"].as_str().unwrap();
                node["ports"] = json!([
                    {"id": format!("{id}.in"), "width": 4, "height": 6},
                    {"id": format!("{id}.out"), "width": 4, "height": 6},
                ]);
            }
        }
        let expected_path = if hierarchy_workers_available() {
            PrivateGraphLayout::Parallel
        } else {
            PrivateGraphLayout::Sequential
        };
        assert_eq!(private_graph_outcome(&graph), expected_path);
        let expected = eager_layout(graph.clone(), "{}").unwrap();
        assert_eq!(
            layout_json(&graph.to_string(), "{}").unwrap(),
            expected.to_string()
        );

        graph["children"][0]["layoutOptions"] = json!({"elk.scaleFactor":2});
        assert_eq!(private_graph_outcome(&graph), PrivateGraphLayout::Sequential);
    }

    #[test]
    fn probing_a_private_graph_does_not_resolve_native_root_proxies() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutAlgorithmData;
        use org_eclipse_elk_core::org::eclipse::elk::core::options::CoreOptions;
        use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::IPropertyValueProxy;

        struct ResolvedAlgorithmProxy(LayoutAlgorithmData, Arc<AtomicUsize>);
        impl IPropertyValueProxy for ResolvedAlgorithmProxy {
            fn resolve_value(&self, _: &str) -> Option<Arc<dyn Any + Send + Sync>> {
                self.1.fetch_add(1, Ordering::Relaxed);
                Some(Arc::new(self.0.clone()))
            }
        }

        ensure_initialized();
        let algorithm = LayoutMetaDataService::get_instance()
            .get_algorithm_data("org.eclipse.elk.layered").unwrap();
        let count = |private| {
            let root = JsonImporter::new().transform(sibling_graph()).unwrap();
            let calls = Arc::new(AtomicUsize::new(0));
            let proxy = Arc::new(ResolvedAlgorithmProxy(algorithm.clone(), calls.clone()));
            {
                let mut node = root.borrow_mut();
                let props = node.connectable().shape().graph_element().properties_mut();
                // The normal option validator eagerly resolves every proxy. Leave
                // this one live until the depth-first algorithm lookup.
                props.set_property(CoreOptions::VALIDATE_OPTIONS, Some(false));
                props.set_property_proxy(CoreOptions::RESOLVED_ALGORITHM.id(), proxy);
            }
            let mut engine = RecursiveGraphLayoutEngine::new();
            if private {
                assert_eq!(engine.layout_private_graph(&root), PrivateGraphLayout::Sequential);
            } else {
                engine.layout(&root, &mut BasicProgressMonitor::new());
            }
            calls.load(Ordering::Relaxed)
        };
        let recursive_calls = count(false);
        assert!(recursive_calls > 0);
        assert_eq!(count(true), recursive_calls);
    }

    #[test]
    fn private_hierarchy_failure_replays_the_first_depth_first_error() {
        let _exclusive = HIERARCHY_TEST.lock().unwrap();
        let mut graph = sibling_graph();
        for branch in [0, 2] {
            graph["children"][branch]["edges"][0]["sources"] = json!([format!("b{branch}")]);
        }
        // The heavier third branch becomes ready first in the parallel queue.
        for j in 0..40 {
            graph["children"][2]["children"].as_array_mut().unwrap()
                .push(json!({"id":format!("extra{j}"), "width":10, "height":15}));
        }
        if hierarchy_workers_available() {
            assert_eq!(private_graph_outcome(&graph), PrivateGraphLayout::RetrySequentially);
        }
        let expected = eager_layout(graph.clone(), "{}").unwrap_err();
        assert!(expected.contains("of edge ElkEdge \"e0-1\" "));
        assert_eq!(layout_value(graph.clone(), "{}").unwrap_err(), expected);
        assert_eq!(layout_json(&graph.to_string(), "{}").unwrap_err(), expected);
    }

    #[test]
    fn hierarchy_and_algorithm_boundaries_keep_recursive_semantics() {
        let _exclusive = HIERARCHY_TEST.lock().unwrap();
        for options in [
            json!({"elk.hierarchyHandling":"INCLUDE_CHILDREN"}),
            json!({"elk.algorithm":"box"}),
            json!({"elk.scaleFactor":2}),
        ] {
            let mut graph = sibling_graph();
            graph["children"][1]["layoutOptions"] = options;
            assert_eq!(private_graph_outcome(&graph), PrivateGraphLayout::Sequential);
            assert_eq!(layout_value(graph.clone(), "{}"), eager_layout(graph, "{}"));
        }
        let mut graph = sibling_graph();
        graph["edges"][0]["targets"] = json!(["n2-12"]);
        assert_eq!(layout_value(graph.clone(), "{}"), eager_layout(graph, "{}"));
    }

    #[test]
    fn shared_defaults_and_owned_values_preserve_every_registered_provider() {
        for algorithm in [
            "layered",
            "force",
            "stress",
            "mrtree",
            "radial",
            "rectpacking",
            "disco",
            "sporeOverlap",
            "sporeCompaction",
            "vertiflex",
        ] {
            let graph = json!({
                "id":"root", "custom":{"keep":true},
                "children":[{"id":"a","width":30,"height":20},{"id":"b","width":40,"height":25}],
                "edges":[{"id":"ab","sources":["a"],"targets":["b"]}]
            });
            let options =
                json!({"elk.algorithm":algorithm,"elk.randomSeed":1,"elk.spacing.nodeNode":35})
                    .to_string();
            // Every registered provider lays out this graph, as ELK Java does.
            let expected = eager_layout(graph.clone(), &options)
                .map(|value| serde_json::to_string(&value).unwrap());
            assert!(expected.is_ok(), "{algorithm}: {expected:?}");
            let actual = layout_value(graph.clone(), &options)
                .map(|value| serde_json::to_string(&value).unwrap());
            assert_eq!(actual, expected, "{algorithm}");
            assert_eq!(
                layout_json(&graph.to_string(), &options),
                expected,
                "{algorithm}"
            );
        }
    }

    #[test]
    fn owned_value_errors_match_the_eager_pipeline() {
        for graph in [
            Value::Null,
            json!([]),
            json!({"id":"root","edges":[{"id":"e","sources":["missing"],"targets":["also-missing"]}]}),
        ] {
            let expected = eager_layout(graph.clone(), "{}").unwrap_err();
            assert_eq!(layout_value(graph, "{}").unwrap_err(), expected);
        }
    }

    // Reference eager-import path: actually materialize defaults before plain import,
    // and retain the original import indexes through layout and transfer.
    fn eager_layout(mut input: Value, options: &str) -> Result<Value, String> {
        ensure_initialized();
        catch_layout(|| {
            reference_merge_global_options(&mut input, options)?;
            let shared = Rc::new(RefCell::new(input));
            let mut importer = JsonImporter::new();
            let root = importer
                .transform_shared(shared.clone())
                .map_err(|e| e.to_string())?;
            ElkLayered::reset_trace_step_counter();
            RecursiveGraphLayoutEngine::new().layout(&root, &mut BasicProgressMonitor::new());
            importer.transfer_layout(&root).map_err(|e| e.to_string())?;
            let result = std::mem::take(&mut *shared.borrow_mut());
            Ok(result)
        })
    }

    #[test]
    fn shared_defaults_match_eager_options_and_output() {
        ensure_initialized();
        let options = r#"{"elk.algorithm":"layered","elk.direction":"DOWN","org.eclipse.elk.direction":"UP","unknown.option":"global","elk.port.side":"EAST","elk.spacing.nodeNode":35}"#;
        // Compare raw effective option order as well as values, for both serde
        // Map backends (workspace preserve_order and standalone sorted maps).
        for element in [
            json!({}),
            json!({"layoutOptions":{"org.eclipse.elk.direction":"RIGHT","unknown.option":"local"}}),
            json!({"properties":{"direction":"LEFT","elk.direction":"RIGHT"}}),
            json!({"layoutOptions":null,"properties":{"elk.direction":"LEFT"}}),
            json!({"properties":false}),
            json!({"layoutOptions":{},"properties":{"elk.direction":"LEFT"}}),
        ] {
            let mut eager = element.clone();
            reference_merge_global_options(&mut eager, options).unwrap();
            let expected = eager
                .get("layoutOptions")
                .and_then(Value::as_object)
                .or_else(|| eager.get("properties").and_then(Value::as_object));
            let expected: Vec<_> = expected
                .into_iter()
                .flat_map(|map| map.iter())
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            let defaults = GlobalOptions::parse(options).unwrap();
            let mut actual = Vec::new();
            defaults
                .visit_effective(element.as_object().unwrap(), |key, value, _is_default| {
                    actual.push((key.to_owned(), value.clone()));
                    Ok::<_, ()>(())
                })
                .unwrap();
            assert_eq!(actual, expected);
        }

        let graph = json!({
            "id":"root", "custom":{"preserved":[1,2,3]},
            "layoutOptions":{"org.eclipse.elk.direction":"RIGHT","unknown.option":"authored"},
            "children":[
                {"id":"a","width":30,"height":20,"properties":{"direction":"LEFT"},
                 "ports":[{"id":"out","width":0,"height":0}],
                 "labels":[{"text":"A","width":8,"height":8}]},
                {"id":"b","width":40,"height":25,"ports":[{"id":"in","width":0,"height":0,"layoutOptions":{"elk.port.side":"WEST"}}]}
            ],
            "edges":[{"id":"ab","sources":["out"],"targets":["in"],
                      "labels":[{"text":"AB","width":16,"height":8}]}]
        });
        for globals in [
            "",
            "{}",
            "[]",
            options,
            r#"{"unknown.option":{"preserved":true}}"#,
            r#"{"elk.direction":"invalid","elk.spacing.nodeNode":null}"#,
        ] {
            assert_eq!(
                layout_value(graph.clone(), globals)
                    .map(|value| serde_json::to_string(&value).unwrap()),
                eager_layout(graph.clone(), globals)
                    .map(|value| serde_json::to_string(&value).unwrap()),
                "{globals}"
            );
        }
        let output = layout_value(graph.clone(), options).unwrap();
        assert_eq!(output["layoutOptions"]["unknown.option"], "authored");
        assert_eq!(output["children"][0]["properties"]["direction"], "LEFT");
        assert_eq!(
            output["children"][0]["ports"][0]["layoutOptions"]["unknown.option"],
            "global"
        );
        assert_eq!(
            output["children"][0]["labels"][0]["layoutOptions"]["unknown.option"],
            "global"
        );
        assert_eq!(
            output["edges"][0]["layoutOptions"]["unknown.option"],
            "global"
        );
        assert_eq!(
            output["edges"][0]["labels"][0]["layoutOptions"]["unknown.option"],
            "global"
        );
        assert_eq!(output["custom"], graph["custom"]);
        assert_eq!(
            serde_json::to_string(&output).unwrap(),
            serde_json::to_string(&eager_layout(graph, options).unwrap()).unwrap()
        );
    }

    #[test]
    fn owned_value_and_string_boundaries_preserve_layout_bytes_and_errors() {
        let graph = json!({
            "id":"root",
            "children":[
                {"id":"a","width":30.1,"height":20.3,"ports":[{"id":"out","width":0,"height":0,"layoutOptions":{"elk.port.side":"EAST"}}]},
                {"id":"b","width":40.5,"height":25.25,"ports":[{"id":"in","width":0,"height":0,"layoutOptions":{"elk.port.side":"WEST"}}]}
            ],
            "edges":[{"id":"ab","sources":["out"],"targets":["in"]}]
        });
        for options in [
            "{}",
            r#"{"elk.direction":"DOWN","org.eclipse.elk.direction":"RIGHT"}"#,
        ] {
            let legacy = layout_json(&graph.to_string(), options).unwrap();
            let owned = layout_value(graph.clone(), options).unwrap();
            assert_eq!(serde_json::to_string(&owned).unwrap(), legacy);
        }
        assert_eq!(
            layout_value(json!({}), "invalid").unwrap_err(),
            layout_json("{}", "invalid").unwrap_err()
        );
    }

    #[test]
    fn global_aliases_keep_first_spelling_and_authored_values_on_every_element() {
        ensure_initialized();
        let globals = r#"{"elk.direction":"DOWN","org.eclipse.elk.direction":"UP"}"#;
        let parsed: Value = serde_json::from_str(globals).unwrap();
        let (first, value) = parsed.as_object().unwrap().iter().next().unwrap();
        let mut graph = json!({
            "children": [{"properties":{"elk.direction":"LEFT"}, "ports":[{},{}]}],
            "edges":[{}], "labels":[{}]
        });
        merge_global_options(&mut graph, globals).unwrap();
        assert_eq!(
            graph["children"][0]["properties"],
            json!({"elk.direction":"LEFT"})
        );
        for element in [
            &graph,
            &graph["children"][0]["ports"][0],
            &graph["children"][0]["ports"][1],
            &graph["edges"][0],
            &graph["labels"][0],
        ] {
            assert_eq!(element["layoutOptions"].as_object().unwrap().len(), 1);
            assert_eq!(&element["layoutOptions"][first], value);
        }
        let once = graph.clone();
        merge_global_options(&mut graph, globals).unwrap();
        assert_eq!(graph, once);
    }

    #[test]
    fn repeated_global_options_resolve_once_and_preserve_recursive_alias_precedence() {
        ensure_initialized();
        let mut graph = json!({
            "layoutOptions": {"elk.direction": "RIGHT"},
            "children": (0..64).map(|_| json!({
                "properties": {"elk.direction": "LEFT", "unknown.option": "local"},
                "ports": [{}], "edges": [{}], "labels": [{}]
            })).collect::<Vec<_>>()
        });
        let globals = json!({"org.eclipse.elk.direction": "DOWN", "unknown.option": "global"});
        let mut ids = FxHashMap::default();
        let resolved: Vec<_> = globals
            .as_object()
            .unwrap()
            .iter()
            .map(|(key, value)| (key.as_str(), value, canonical_option_id(&mut ids, key)))
            .collect();
        apply_global_options_recursive(&mut graph, &resolved, &mut ids);
        assert_eq!(ids.len(), 3); // Distinct spellings, independent of element count.
        assert_eq!(graph["layoutOptions"]["elk.direction"], "RIGHT");
        assert!(graph["layoutOptions"]
            .get("org.eclipse.elk.direction")
            .is_none());
        for child in graph["children"].as_array().unwrap() {
            assert_eq!(child["properties"]["elk.direction"], "LEFT");
            assert_eq!(child["properties"]["unknown.option"], "local");
            assert!(child["properties"]
                .get("org.eclipse.elk.direction")
                .is_none());
            for field in ["ports", "edges", "labels"] {
                assert_eq!(child[field][0]["layoutOptions"], globals);
            }
        }
        let previous = graph.clone();
        merge_global_options(&mut graph, &globals.to_string()).unwrap();
        assert_eq!(graph, previous);
    }

    #[test]
    fn test_simple_layout() {
        let graph = r#"{
            "id": "root",
            "layoutOptions": { "elk.direction": "RIGHT" },
            "children": [
                { "id": "n1", "width": 10, "height": 10 },
                { "id": "n2", "width": 10, "height": 10 }
            ],
            "edges": [{
                "id": "e1",
                "sources": ["n1"],
                "targets": ["n2"]
            }]
        }"#;

        let result = layout_json(graph, "{}").unwrap();
        let value: Value = serde_json::from_str(&result).unwrap();
        assert!(value["children"][0]["x"].as_f64().is_some());
    }

    #[test]
    fn test_global_options_as_defaults() {
        let graph = r#"{
            "id": "root",
            "layoutOptions": { "elk.direction": "RIGHT" },
            "children": [
                { "id": "n1", "width": 10, "height": 10 },
                { "id": "n2", "width": 10, "height": 10 }
            ],
            "edges": [{
                "id": "e1",
                "sources": ["n1"],
                "targets": ["n2"]
            }]
        }"#;

        // Global option should NOT override concrete element option
        let result = layout_json(graph, r#"{"org.eclipse.elk.direction": "DOWN"}"#).unwrap();
        let value: Value = serde_json::from_str(&result).unwrap();
        // Layout is RIGHT, so children have same y but different x
        let y0 = value["children"][0]["y"].as_f64().unwrap();
        let y1 = value["children"][1]["y"].as_f64().unwrap();
        assert_eq!(y0, y1, "RIGHT layout should produce same y for both nodes");
    }

    #[test]
    fn test_known_algorithms() {
        let result = known_layout_algorithms().unwrap();
        let value: Value = serde_json::from_str(&result).unwrap();
        assert!(!value.as_array().unwrap().is_empty());
    }

    #[test]
    fn test_known_options() {
        let result = known_layout_options().unwrap();
        let value: Value = serde_json::from_str(&result).unwrap();
        assert!(!value.as_array().unwrap().is_empty());
    }

    #[test]
    fn test_known_categories() {
        let result = known_layout_categories().unwrap();
        let value: Value = serde_json::from_str(&result).unwrap();
        assert!(!value.as_array().unwrap().is_empty());
    }

    #[test]
    fn test_streaming_layout_json_matches_layout_value_byte_for_byte() {
        let cases = [
            // Flat layered with custom metadata, ports, labels, and junction points
            r#"{
                "id": "root",
                "customMeta": { "tag": "abc", "count": 3 },
                "layoutOptions": {
                    "org.eclipse.elk.algorithm": "org.eclipse.elk.layered",
                    "org.eclipse.elk.direction": "RIGHT",
                    "org.eclipse.elk.edgeRouting": "ORTHOGONAL"
                },
                "children": [
                    {
                        "id": "n\"1",
                        "width": 40,
                        "height": 30,
                        "extra": true,
                        "labels": [{ "text": "L1", "width": 15, "height": 10 }],
                        "ports": [{ "id": "p1", "width": 5, "height": 5, "labels": [{ "text": "P", "width": 6, "height": 6 }] }]
                    },
                    { "id": "n2", "width": 40, "height": 30 },
                    { "id": "n3", "width": 40, "height": 30 }
                ],
                "edges": [
                    { "id": "e\\1", "sources": ["p1"], "targets": ["n2"], "labels": [{ "text": "E1", "width": 12, "height": 8 }] },
                    { "id": "e2", "sources": ["p1"], "targets": ["n3"], "customEdge": [1, 2] }
                ]
            }"#,
            // Nested compound graph with INCLUDE_CHILDREN and integer IDs
            r#"{
                "id": 0,
                "layoutOptions": {
                    "org.eclipse.elk.algorithm": "org.eclipse.elk.layered",
                    "org.eclipse.elk.hierarchyHandling": "INCLUDE_CHILDREN"
                },
                "children": [
                    {
                        "id": 1,
                        "children": [
                            { "id": 10, "width": 30, "height": 20 },
                            { "id": 11, "width": 30, "height": 20 }
                        ],
                        "edges": [
                            { "id": 100, "sources": [10], "targets": [11] }
                        ]
                    },
                    {
                        "id": 2,
                        "children": [
                            { "id": 20, "width": 30, "height": 20 }
                        ]
                    }
                ],
                "edges": [
                    { "id": 200, "sources": [11], "targets": [20] }
                ]
            }"#,
            // Spline routing + float coordinates
            r#"{
                "id": "root",
                "layoutOptions": {
                    "org.eclipse.elk.algorithm": "org.eclipse.elk.layered",
                    "org.eclipse.elk.edgeRouting": "SPLINES"
                },
                "children": [
                    { "id": "a", "width": 37.5, "height": 25.25 },
                    { "id": "b", "width": 41.5, "height": 19.75 },
                    { "id": "c", "width": 33.0, "height": 22.0 }
                ],
                "edges": [
                    { "id": "e1", "sources": ["a"], "targets": ["b"] },
                    { "id": "e2", "sources": ["a"], "targets": ["c"] },
                    { "id": "e3", "sources": ["b"], "targets": ["c"] }
                ]
            }"#,
        ];

        for (idx, graph) in cases.iter().enumerate() {
            let streamed = layout_json(graph, "{}").unwrap();
            let input: Value = serde_json::from_str(graph).unwrap();
            let via_value = serde_json::to_string(&layout_value(input, "{}").unwrap()).unwrap();
            assert_eq!(
                streamed, via_value,
                "streaming layout_json must match layout_value byte-for-byte (case {idx})"
            );
        }

        // Duplicate node ID with an edge on the earlier node must return the exact same error.
        let dup_graph = r#"{
            "id": "root",
            "children": [
                { "id": "dup", "width": 10, "height": 10, "edges": [{ "id": "e1", "sources": ["dup"], "targets": ["dup"] }] },
                { "id": "dup", "width": 10, "height": 10 }
            ]
        }"#;
        let streamed_err = layout_json(dup_graph, "{}").unwrap_err();
        let value_err = layout_value(serde_json::from_str(dup_graph).unwrap(), "{}").unwrap_err();
        assert_eq!(streamed_err, value_err);
    }

    #[test]
    fn topdown_root_keeps_the_core_padding_read_before_algorithm_layout() {
        for (algorithm, first_x) in [("mrtree", 12.0), ("force", 35.64073876233889)] {
            let result = layout_value(json!({
                "id": "root", "width": 300, "height": 300,
                "layoutOptions": {
                    "elk.algorithm": algorithm,
                    "elk.topdownLayout": true,
                    "elk.topdown.nodeType": "ROOT_NODE"
                },
                "children": [{"id":"n0","width":10,"height":10},{"id":"n1","width":10,"height":10}],
                "edges": [{"id":"e0","sources":["n0"],"targets":["n1"]}]
            }), "{}").unwrap();
            assert!(
                (result["children"][0]["x"].as_f64().unwrap() - first_x).abs() <= 1e-6,
                "{algorithm}"
            );
        }
    }

    #[test]
    fn algorithm_specific_defaults_match_java_on_a_fork_and_an_isolated_node() {
        // ELK v0.12.2, default options. The extra component exercises packing
        // and the two outgoing edges exercise MRTree's level-dependent routing.
        for (algorithm, width, height) in [
            ("force", 387.19922590605574, 352.43072782893483),
            ("stress", 322.13329596693893, 322.4938787931747),
            ("mrtree", 140.0, 170.0),
        ] {
            let children =
                ["a", "b", "c", "d"].map(|id| json!({"id": id, "width": 40, "height": 30}));
            let input = json!({
                "id": "root",
                "layoutOptions": {"org.eclipse.elk.algorithm": algorithm},
                "children": children,
                "edges": [
                    {"id": "e0", "sources": ["a"], "targets": ["b"]},
                    {"id": "e1", "sources": ["a"], "targets": ["c"]}
                ]
            });
            let result = layout_value(input, "{}").unwrap();
            assert!(
                (result["width"].as_f64().unwrap() - width).abs() <= 1e-6,
                "{algorithm}"
            );
            assert!(
                (result["height"].as_f64().unwrap() - height).abs() <= 1e-6,
                "{algorithm}"
            );
            if algorithm == "mrtree" {
                let section = &result["edges"][0]["sections"][0];
                assert_eq!(section["bendPoints"].as_array().unwrap().len(), 1);
                assert_eq!(section["endPoint"]["x"].as_f64(), Some(40.0));
                assert_eq!(section["endPoint"]["y"].as_f64(), Some(70.0));
            }
        }
    }
}
