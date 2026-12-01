'use strict';

/**
 * @openedges/elk-layout (elk-rs) Browser Worker script — runs in a Web Worker
 * or exports an in-process FakeWorker backed by the browser ESM WASM bundle.
 *
 * Contains no Node.js globals or builtins so browser bundlers can bundle it
 * without externalizing Node modules.
 */

// Detect Web Worker environment
var isWebWorker = typeof self !== 'undefined' && typeof self.postMessage === 'function' && typeof window === 'undefined';

// --- Lazy, retryable WASM initialization ---

var wasmBackend = null;
var wasmReady;

function getWasm() {
  if (wasmBackend) {
    return Promise.resolve(wasmBackend);
  }
  if (!wasmReady) {
    wasmReady = import('../dist/wasm/org_eclipse_elk_wasm.js').then(function(mod) {
      if (mod.default && typeof mod.default === 'function') {
        return Promise.resolve(mod.default()).then(function() {
          wasmBackend = mod;
          return mod;
        });
      }
      wasmBackend = mod;
      return mod;
    }).catch(function(err) {
      wasmReady = undefined;
      throw err;
    });
  }
  return wasmReady;
}

// --- Command handling (shared between Web Worker and FakeWorker) ---

var workerTextEncoder = typeof TextEncoder !== 'undefined' ? new TextEncoder() : null;
var workerTextDecoder = typeof TextDecoder !== 'undefined' ? new TextDecoder('utf-8') : null;
var workerEmptyOptionsUtf8 = workerTextEncoder ? workerTextEncoder.encode('{}') : null;
var WORKER_BYTES_MIN_LEN = 256;

var workerWasmMemCache = typeof WeakMap !== 'undefined' ? new WeakMap() : null;
function getWorkerWasmMemory(backend) {
  if (workerWasmMemCache) {
    var mem = workerWasmMemCache.get(backend);
    if (!mem) {
      mem = backend.wasm_memory();
      workerWasmMemCache.set(backend, mem);
    }
    return mem;
  }
  return backend.wasm_memory();
}

function serializeOptions(layoutOptions) {
  if (!layoutOptions) {
    return '{}';
  }
  if (typeof layoutOptions.toJSON === 'function') {
    var custom = JSON.stringify(layoutOptions);
    return typeof custom === 'string' ? custom : '{}';
  }
  for (var key in layoutOptions) {
    if (Object.prototype.hasOwnProperty.call(layoutOptions, key)) {
      var serialized = JSON.stringify(layoutOptions);
      return typeof serialized === 'string' ? serialized : '{}';
    }
  }
  return '{}';
}

function handleCommand(backend, msg) {
  switch (msg.cmd) {
    case 'register':
      // All algorithms are built-in; nothing to register
      return null;

    case 'layout': {
      var graphJson = JSON.stringify(msg.graph);
      var optionsJson = serializeOptions(msg.layoutOptions);
      var resultJson;
      if (workerTextEncoder
          && workerTextDecoder
          && typeof backend.layout_json_io === 'function'
          && typeof backend.wasm_memory === 'function'
          && typeof backend.io_input_ptr === 'function'
          && typeof backend.io_output_ptr === 'function'
          && typeof graphJson === 'string'
          && graphJson.length >= WORKER_BYTES_MIN_LEN) {
        var mem = getWorkerWasmMemory(backend);
        var maxBytes = graphJson.length * 3 + optionsJson.length * 3;
        var inPtr = backend.io_input_ptr(maxBytes);
        var inView = new Uint8Array(mem.buffer, inPtr, maxBytes);
        var gRes = workerTextEncoder.encodeInto(graphJson, inView);
        var oRes = workerTextEncoder.encodeInto(optionsJson, inView.subarray(gRes.written));
        var outLen = backend.layout_json_io(gRes.written, oRes.written);
        var outPtr = backend.io_output_ptr();
        resultJson = workerTextDecoder.decode(new Uint8Array(mem.buffer, outPtr, outLen));
      } else if (workerTextEncoder
          && typeof backend.layout_json_bytes === 'function'
          && typeof graphJson === 'string'
          && graphJson.length >= WORKER_BYTES_MIN_LEN) {
        var optBytes = (optionsJson === '{}' || optionsJson === '')
          ? workerEmptyOptionsUtf8
          : workerTextEncoder.encode(optionsJson);
        resultJson = backend.layout_json_bytes(workerTextEncoder.encode(graphJson), optBytes);
      } else {
        resultJson = backend.layout_json(graphJson, optionsJson);
      }
      return JSON.parse(resultJson);
    }

    case 'algorithms':
      return JSON.parse(backend.known_layout_algorithms());

    case 'options':
      return JSON.parse(backend.known_layout_options());

    case 'categories':
      return JSON.parse(backend.known_layout_categories());

    default:
      throw new Error('Unknown command: ' + msg.cmd);
  }
}

function convertError(err) {
  if (err instanceof Error) {
    return { message: err.message };
  }
  if (typeof err === 'string') {
    return { message: err };
  }
  return { message: String(err) };
}

// --- In-process (fake) Worker for browser main-thread use ---

function FakeWorker() {}

FakeWorker.prototype.postMessage = function(msg) {
  var worker = this;
  setTimeout(function() {
    if (wasmBackend) {
      worker._handleMessage(wasmBackend, msg);
      return;
    }
    getWasm().then(function(backend) {
      worker._handleMessage(backend, msg);
    }).catch(function(err) {
      if (worker.onmessage) {
        worker.onmessage({ data: { id: msg.id, error: convertError(err) } });
      }
    });
  }, 0);
};

FakeWorker.prototype._handleMessage = function(backend, msg) {
  try {
    var result = handleCommand(backend, msg);
    if (this.onmessage) {
      this.onmessage({ data: { id: msg.id, data: result } });
    }
  } catch (err) {
    if (this.onmessage) {
      this.onmessage({ data: { id: msg.id, error: convertError(err) } });
    }
  }
};

FakeWorker.prototype.terminate = function() {
  // Nothing to clean up for in-process worker
};

// --- Web Worker mode ---

if (isWebWorker) {
  self.onmessage = function(e) {
    var msg = e.data;
    if (wasmBackend) {
      try {
        var syncResult = handleCommand(wasmBackend, msg);
        self.postMessage({ id: msg.id, data: syncResult });
      } catch (err) {
        self.postMessage({ id: msg.id, error: convertError(err) });
      }
      return;
    }
    getWasm().then(function(backend) {
      try {
        var result = handleCommand(backend, msg);
        self.postMessage({ id: msg.id, data: result });
      } catch (err) {
        self.postMessage({ id: msg.id, error: convertError(err) });
      }
    }).catch(function(err) {
      self.postMessage({ id: msg.id, error: convertError(err) });
    });
  };
}

// --- Exports ---

if (typeof module !== 'undefined' && module.exports) {
  Object.defineProperty(module.exports, '__esModule', { value: true });
  module.exports.Worker = FakeWorker;
  module.exports.default = FakeWorker;
}
