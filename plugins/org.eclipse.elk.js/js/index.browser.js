'use strict';

/**
 * @openedges/elk-layout (elk-rs) Browser entry point.
 *
 * Uses WASM module directly (direct mode) or via Web Worker.
 */
var ELK = require('./elk-api.js');
var binaryCodec = require('./binary-codec.js');
var guardWasmStack = require('./wasm-stack-guard.js');
var whenReady = guardWasmStack.whenReady;
var browserTextEncoder = typeof TextEncoder !== 'undefined' ? new TextEncoder() : null;
var browserTextDecoder = typeof TextDecoder !== 'undefined' ? new TextDecoder('utf-8') : null;
var emptyOptionsUtf8 = browserTextEncoder ? browserTextEncoder.encode('{}') : null;
var BYTES_FAST_PATH_MIN_LEN = 256;

// The memory of the current instance: the guard (`wasm-stack-guard.js`) replaces the instance
// after a trap, and its `wasm_memory` reads the memory from the glue without a call into WASM. Read
// it after the first call of an operation, which may replace an instance whose replacement failed.
function getBrowserWasmMemory(wasm) {
  return wasm._cachedMemory || unguardedMemory(wasm);
}

// The memory of a module that the guard returned unchanged: it keeps its instance, so its memory.
var unguardedMemories = typeof WeakMap !== 'undefined' ? new WeakMap() : null;
function unguardedMemory(wasm) {
  // A copy of a guarded object: its `wasm_memory` reads the current memory without a call.
  if (wasm.wasm_memory.elkCurrentMemory === true) {
    return wasm.wasm_memory();
  }
  var mem = unguardedMemories ? unguardedMemories.get(wasm) : null;
  if (!mem) {
    mem = wasm.wasm_memory();
    if (unguardedMemories) {
      unguardedMemories.set(wasm, mem);
    }
  }
  return mem;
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
    var maxBytes = graphJson.length * 3 + optionsJson.length * 3;
    var inPtr = wasm.io_input_ptr(maxBytes);
    var mem = getBrowserWasmMemory(wasm);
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
      // The module, unless the guard is creating a new instance after a trap: then the
      // operations wait for it (`whenReady`).
      var usableWasm = function() {
        // From the glue (`__elk_replacing`), as `__elk_recovering` makes a promise for waiting.
        var replacing = resolvedWasm && typeof resolvedWasm.__elk_replacing === 'function'
          && resolvedWasm.__elk_replacing();
        return resolvedWasm && !replacing ? resolvedWasm : null;
      };
      // Whether the glue failed to replace the instance: the next call tries again.
      var failedWasm = function(wasm) {
        return typeof wasm.__elk_failed === 'function' && wasm.__elk_failed();
      };
      var getWasm = function() {
        if (resolvedWasm) {
          return Promise.resolve(resolvedWasm);
        }
        if (!ready) {
          ready = import('../dist/wasm/org_eclipse_elk_wasm.js').then(function(wasm) {
            if (typeof wasm.default === 'function') {
              return Promise.resolve(wasm.default()).then(function() {
                resolvedWasm = guardWasmStack(wasm);
                return resolvedWasm;
              });
            }
            resolvedWasm = guardWasmStack(wasm);
            return resolvedWasm;
          }).catch(function(err) {
            ready = undefined;
            throw err;
          });
        }
        return ready;
      };
      optionsClone.backend = {
        _tryLayoutBinary: function(graph) {
          var wasm = usableWasm();
          // After a failed replacement, layout_json makes the second try and waits for it.
          // So the guard does not start a second try here, which only `whenReady` waits for.
          if (wasm && !failedWasm(wasm)) {
            return binaryCodec.tryLayoutBinary(wasm, graph);
          }
          // On cold init, fall through so elk-api.js snapshots input JSON synchronously.
          return undefined;
        },
        layout_json: function(graph, layoutOptions) {
          var wasm = usableWasm();
          if (wasm) {
            return whenReady(wasm, function(ready) {
              return invokeWasmLayout(ready, graph, layoutOptions);
            });
          }
          return getWasm().then(function(wasm) {
            return whenReady(wasm, function(ready) {
              return invokeWasmLayout(ready, graph, layoutOptions);
            });
          });
        },
        known_layout_algorithms: function() {
          var call = function(ready) { return ready.known_layout_algorithms(); };
          if (usableWasm()) return whenReady(resolvedWasm, call);
          return getWasm().then(function(wasm) { return whenReady(wasm, call); });
        },
        known_layout_options: function() {
          var call = function(ready) { return ready.known_layout_options(); };
          if (usableWasm()) return whenReady(resolvedWasm, call);
          return getWasm().then(function(wasm) { return whenReady(wasm, call); });
        },
        known_layout_categories: function() {
          var call = function(ready) { return ready.known_layout_categories(); };
          if (usableWasm()) return whenReady(resolvedWasm, call);
          return getWasm().then(function(wasm) { return whenReady(wasm, call); });
        },
      };
    }

    super(optionsClone);
  }
}

module.exports = ELKBrowser;
ELKBrowser.default = ELKBrowser;
