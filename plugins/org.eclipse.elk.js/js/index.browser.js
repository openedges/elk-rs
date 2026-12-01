'use strict';

/**
 * @openedges/elk-layout (elk-rs) Browser entry point.
 *
 * Uses WASM module directly (direct mode) or via Web Worker.
 */
var ELK = require('./elk-api.js');
var binaryCodec = require('./binary-codec.js');
var browserTextEncoder = typeof TextEncoder !== 'undefined' ? new TextEncoder() : null;
var browserTextDecoder = typeof TextDecoder !== 'undefined' ? new TextDecoder('utf-8') : null;
var emptyOptionsUtf8 = browserTextEncoder ? browserTextEncoder.encode('{}') : null;
var BYTES_FAST_PATH_MIN_LEN = 256;

var browserWasmMemCache = typeof WeakMap !== 'undefined' ? new WeakMap() : null;

function getBrowserWasmMemory(wasm) {
  if (browserWasmMemCache) {
    var mem = browserWasmMemCache.get(wasm);
    if (!mem) {
      mem = wasm.wasm_memory();
      browserWasmMemCache.set(wasm, mem);
    }
    return mem;
  }
  return wasm.wasm_memory();
}

function invokeWasmLayout(wasm, graphJson, optionsJson) {
  if (browserTextEncoder
      && browserTextDecoder
      && typeof wasm.layout_json_io === 'function'
      && typeof wasm.wasm_memory === 'function'
      && typeof wasm.io_input_ptr === 'function'
      && typeof wasm.io_output_ptr === 'function'
      && typeof graphJson === 'string'
      && typeof optionsJson === 'string'
      && graphJson.length >= BYTES_FAST_PATH_MIN_LEN) {
    var mem = getBrowserWasmMemory(wasm);
    var maxBytes = graphJson.length * 3 + optionsJson.length * 3;
    var inPtr = wasm.io_input_ptr(maxBytes);
    var inView = new Uint8Array(mem.buffer, inPtr, maxBytes);
    var gRes = browserTextEncoder.encodeInto(graphJson, inView);
    var oRes = browserTextEncoder.encodeInto(optionsJson, inView.subarray(gRes.written));
    var outLen = wasm.layout_json_io(gRes.written, oRes.written);
    var outPtr = wasm.io_output_ptr();
    return browserTextDecoder.decode(new Uint8Array(mem.buffer, outPtr, outLen));
  }
  if (browserTextEncoder
      && typeof wasm.layout_json_bytes === 'function'
      && typeof graphJson === 'string'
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
        _tryLayoutBinary: function(graph) {
          if (resolvedWasm) {
            return binaryCodec.tryLayoutBinary(resolvedWasm, graph);
          }
          // On cold init, fall through so elk-api.js snapshots input JSON synchronously.
          return undefined;
        },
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

module.exports = ELKBrowser;
ELKBrowser.default = ELKBrowser;
