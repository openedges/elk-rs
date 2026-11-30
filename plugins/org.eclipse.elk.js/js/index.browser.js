'use strict';

/**
 * @openedges/elk-layout (elk-rs) Browser entry point.
 *
 * Uses WASM module directly (direct mode) or via Web Worker.
 */
var ELK = require('./elk-api.js');
var browserTextEncoder = typeof TextEncoder !== 'undefined' ? new TextEncoder() : null;
var emptyOptionsUtf8 = browserTextEncoder ? browserTextEncoder.encode('{}') : null;
var BYTES_FAST_PATH_MIN_LEN = 256;

function invokeWasmLayout(wasm, graphJson, optionsJson) {
  if (browserTextEncoder
      && typeof wasm.layout_json_bytes === 'function'
      && graphJson.length >= BYTES_FAST_PATH_MIN_LEN) {
    var optBytes = (optionsJson === '{}' || optionsJson === '')
      ? emptyOptionsUtf8
      : browserTextEncoder.encode(optionsJson);
    return wasm.layout_json_bytes(browserTextEncoder.encode(graphJson), optBytes);
  }
  return wasm.layout_json(graphJson, optionsJson);
}

class ELKBrowser extends ELK {
  constructor(options = {}) {
    var optionsClone = Object.assign({}, options);

    // If no worker requested, try direct WASM
    if (!optionsClone.backend
        && typeof optionsClone.workerUrl === 'undefined'
        && typeof optionsClone.workerFactory === 'undefined') {
      // Keep the constructor synchronous; every public operation already returns
      // a Promise and waits for the same lazy WASM initialization.
      var ready;
      var resolvedWasm = null;
      var getWasm = function() {
        if (!ready) {
          ready = import('../dist/wasm/org_eclipse_elk_wasm.js').then(function(wasm) {
            if (typeof wasm.default === 'function') {
              return Promise.resolve(wasm.default()).then(function() {
                resolvedWasm = wasm;
                return wasm;
              });
            }
            resolvedWasm = wasm;
            return wasm;
          }).catch(function(err) {
            ready = undefined;
            throw err;
          });
        }
        return ready;
      };
      optionsClone.backend = {
        layout_json: function(graph, layoutOptions) {
          if (resolvedWasm) {
            return invokeWasmLayout(resolvedWasm, graph, layoutOptions);
          }
          return getWasm().then(function(wasm) { return invokeWasmLayout(wasm, graph, layoutOptions); });
        },
        known_layout_algorithms: function() {
          if (resolvedWasm) return resolvedWasm.known_layout_algorithms();
          return getWasm().then(function(wasm) { return wasm.known_layout_algorithms(); });
        },
        known_layout_options: function() {
          if (resolvedWasm) return resolvedWasm.known_layout_options();
          return getWasm().then(function(wasm) { return wasm.known_layout_options(); });
        },
        known_layout_categories: function() {
          if (resolvedWasm) return resolvedWasm.known_layout_categories();
          return getWasm().then(function(wasm) { return wasm.known_layout_categories(); });
        },
      };
    }

    super(optionsClone);
  }
}

Object.defineProperty(module.exports, "__esModule", { value: true });
module.exports = ELKBrowser;
ELKBrowser.default = ELKBrowser;
