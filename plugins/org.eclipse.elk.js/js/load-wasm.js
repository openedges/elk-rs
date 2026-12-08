'use strict';

// Node.js only: the release web-target glue needs synchronous initialization.
// wasm-bindgen's nodejs-target glue has no initSync and initializes itself.
var guardWasmStack = require('./wasm-stack-guard.js');
var backend;
var EMPTY_OPTIONS_BUF = Buffer.from('{}');
// A Buffer over the linear memory, for each `WebAssembly.Memory`: keyed by the memory, so that an
// instance that the guard replaced does not stay reachable through it.
var linearBufCache = new WeakMap();
var BYTES_FAST_PATH_MIN_LEN = 256;

function hasLinearIo(wasm) {
  return typeof wasm.layout_json_io === 'function'
    && typeof wasm.wasm_memory === 'function'
    && typeof wasm.io_input_ptr === 'function'
    && typeof wasm.io_output_ptr === 'function';
}

function wrapWasmBackend(wasm) {
  var useLinearIo = hasLinearIo(wasm);
  if (!useLinearIo && typeof wasm.layout_json_bytes !== 'function') {
    return wasm;
  }
  // The guard (`wasm-stack-guard.js`) replaces the instance after a trap; `_cachedMemory`
  // is the memory of its current instance. Nothing here may keep the memory of an old one.
  var cachedMemory = useLinearIo && !wasm._cachedMemory ? wasm.wasm_memory() : null;

  function currentMemory() {
    return wasm._cachedMemory || cachedMemory;
  }

  function getLinearBuf() {
    var memory = currentMemory();
    var ab = memory.buffer;
    var entry = linearBufCache.get(memory);
    if (!entry || entry.ab !== ab) {
      entry = { ab: ab, buf: Buffer.from(ab) };
      linearBufCache.set(memory, entry);
    }
    return entry.buf;
  }

  function invokeJsonIoNode(graphJson, optionsJson) {
    var gBytes = Buffer.byteLength(graphJson, 'utf8');
    var oBytes = optionsJson === '{}'
      ? 2
      : optionsJson === ''
        ? 0
        : Buffer.byteLength(optionsJson, 'utf8');
    var inPtr = wasm.io_input_ptr(gBytes + oBytes);
    var buf = getLinearBuf();
    var gWritten = gBytes > 0 ? buf.write(graphJson, inPtr, gBytes, 'utf8') : 0;
    var oWritten = oBytes > 0 ? buf.write(optionsJson, inPtr + gWritten, oBytes, 'utf8') : 0;
    var outLen = wasm.layout_json_io(gWritten, oWritten);
    var outPtr = wasm.io_output_ptr();
    return getLinearBuf().toString('utf8', outPtr, outPtr + outLen);
  }

  var wrapped = {
    layout_json: function(graphJson, optionsJson) {
      if (useLinearIo && typeof graphJson === 'string' && typeof optionsJson === 'string') {
        if (graphJson.length >= BYTES_FAST_PATH_MIN_LEN) {
          return invokeJsonIoNode(graphJson, optionsJson);
        }
        return wasm.layout_json(graphJson, optionsJson);
      }
      if (typeof wasm.layout_json_bytes === 'function'
          && typeof graphJson === 'string'
          && graphJson.length >= BYTES_FAST_PATH_MIN_LEN) {
        var optBuf = (optionsJson === '{}' || optionsJson === '')
          ? EMPTY_OPTIONS_BUF
          : Buffer.from(optionsJson, 'utf8');
        return wasm.layout_json_bytes(Buffer.from(graphJson, 'utf8'), optBuf);
      }
      return wasm.layout_json(graphJson, optionsJson);
    },
    layout_json_bytes: wasm.layout_json_bytes,
    known_layout_algorithms: function() { return wasm.known_layout_algorithms(); },
    known_layout_options: function() { return wasm.known_layout_options(); },
    known_layout_categories: function() { return wasm.known_layout_categories(); },
  };
  if (useLinearIo) {
    // Not enumerable: a copy of this object must not keep the memory of the moment.
    Object.defineProperty(wrapped, '_cachedMemory', { get: currentMemory });
    wrapped.wasm_memory = wasm.wasm_memory;
    wrapped.io_input_ptr = wasm.io_input_ptr;
    wrapped.io_output_ptr = wasm.io_output_ptr;
    wrapped.layout_json_io = wasm.layout_json_io;
  }
  if (typeof wasm.layout_binary_io === 'function') {
    wrapped.layout_binary_io = wasm.layout_binary_io;
  }
  if (typeof wasm.wasm_exports === 'function') {
    wrapped.wasm_exports = wasm.wasm_exports;
  }
  return wrapped;
}

module.exports = function loadWasm() {
  if (backend) return backend;
  var wasm;
  try {
    wasm = require('../dist/wasm-node/org_eclipse_elk_wasm.js');
  } catch (error) {
    // Older development builds contain only the web-target glue.
    wasm = require('../dist/wasm/org_eclipse_elk_wasm.js');
  }
  if (typeof wasm.initSync === 'function') {
    var bytes = require('fs').readFileSync(require.resolve('../dist/wasm/org_eclipse_elk_wasm_bg.wasm'));
    wasm.initSync({ module: bytes });
  }
  // A new instance after a trap is created synchronously, as the callers here do not wait.
  backend = wrapWasmBackend(guardWasmStack(wasm, true));
  return backend;
};
