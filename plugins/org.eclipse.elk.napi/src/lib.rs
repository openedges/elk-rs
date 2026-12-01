#[macro_use]
extern crate napi_derive;

#[cfg(all(unix, not(target_env = "musl")))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use napi::bindgen_prelude::{Buffer, Uint8Array};

use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::{binary_api, layout_api};

/// Run ELK layout on a JSON graph string.
///
/// - `graph_json`: ELK graph in JSON format
/// - `options_json`: global layout options as JSON object (merged as defaults)
///
/// Returns the laid-out graph as a JSON string.
#[napi(js_name = "layout_json")]
pub fn layout_json(graph_json: String, options_json: String) -> napi::Result<String> {
    layout_api::layout_json(&graph_json, &options_json)
        .map_err(napi::Error::from_reason)
}

/// Run ELK layout on a compact binary-encoded ELK graph (zero-DOM N-API path).
///
/// - `input`: ELKB v1 binary payload (read directly from the JS Uint8Array backing store)
///
/// Returns an ELKB v1 binary response Buffer (either `STATUS_OK` with geometry/sections
/// or `STATUS_FALLBACK_JSON` signalling the JS caller to fall back to `layout_json`).
#[napi(js_name = "layout_binary")]
pub fn layout_binary(input: Uint8Array) -> napi::Result<Buffer> {
    binary_api::layout_binary(&input)
        .map(Buffer::from)
        .map_err(napi::Error::from_reason)
}

/// Return all registered layout algorithms as a JSON array string.
#[napi(js_name = "known_layout_algorithms")]
pub fn known_layout_algorithms() -> napi::Result<String> {
    layout_api::known_layout_algorithms()
        .map_err(napi::Error::from_reason)
}

/// Return all registered layout options as a JSON array string.
#[napi(js_name = "known_layout_options")]
pub fn known_layout_options() -> napi::Result<String> {
    layout_api::known_layout_options()
        .map_err(napi::Error::from_reason)
}

/// Return all registered layout categories as a JSON array string.
#[napi(js_name = "known_layout_categories")]
pub fn known_layout_categories() -> napi::Result<String> {
    layout_api::known_layout_categories()
        .map_err(napi::Error::from_reason)
}
