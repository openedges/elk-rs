'use strict';

// Node.js only: the release web-target glue needs synchronous initialization.
// wasm-bindgen's nodejs-target glue has no initSync and initializes itself.
var backend;
var EMPTY_OPTIONS_BUF = Buffer.from('{}');
var BYTES_FAST_PATH_MIN_LEN = 256;

function wrapWasmBackend(wasm) {
  if (typeof wasm.layout_json_bytes !== 'function') {
    return wasm;
  }
  return {
    layout_json: function(graphJson, optionsJson) {
      if (graphJson.length >= BYTES_FAST_PATH_MIN_LEN) {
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
  backend = wrapWasmBackend(wasm);
  return backend;
};
