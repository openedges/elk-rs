'use strict';

/**
 * @openedges/elk-layout (elk-rs) Worker script — runs in Web Worker or Node.js worker_threads.
 *
 * Loads the WASM module and handles the elkjs-compatible message protocol.
 * Also exports a `Worker` class for in-process use (like elkjs's fake worker).
 */

// Detect environment
var isWebWorker = typeof self !== 'undefined' && typeof self.postMessage === 'function' && typeof window === 'undefined';

// --- Platform detection (shared with index.js) ---

var _isMuslCached = null;

function isMusl() {
  if (_isMuslCached !== null) {
    return _isMuslCached;
  }
  try {
    var report = typeof process !== 'undefined' && process.report && process.report.getReport && process.report.getReport();
    if (report && report.header) {
      _isMuslCached = !report.header.glibcVersionRuntime;
      return _isMuslCached;
    }
  } catch (e) {
    // Fall back to glibc when runtime report is unavailable
  }
  _isMuslCached = false;
  return _isMuslCached;
}

function platformTriple() {
  if (typeof process === 'undefined' || !process.platform || !process.arch) {
    return null;
  }
  var platform = process.platform;
  var arch = process.arch;
  if (platform === 'linux' && arch === 'x64') {
    return isMusl() ? 'linux-x64-musl' : 'linux-x64-gnu';
  }
  var tripleMap = {
    'darwin-arm64': 'darwin-arm64',
    'darwin-x64': 'darwin-x64',
    'linux-arm64': 'linux-arm64-gnu',
    'win32-x64': 'win32-x64-msvc',
  };
  var key = platform + '-' + arch;
  return tripleMap[key] || null;
}

function loadNativeAddon() {
  if (typeof require !== 'function') {
    return null;
  }
  var triple = platformTriple();
  // 1. Try platform-specific NAPI package
  if (triple) {
    try { return require('@openedges/elk-layout-' + triple); } catch (e) {}
  }
  // 2. Try platform-specific local .node file
  if (triple) {
    try { return require('../dist/elk-layout.' + triple + '.node'); } catch (e) {}
  }
  // 3. Try generic local .node file
  try { return require('../dist/elk-layout.node'); } catch (e) {}
  return null;
}

// --- In-process (fake) Worker for Node.js direct use ---

function FakeWorker() {
  var _this = this;
  this._backend = null;
  this._initPromise = null;
}

FakeWorker.prototype._ensureBackend = function() {
  if (this._backend) return Promise.resolve(this._backend);
  if (this._initPromise) return this._initPromise;

  var self = this;
  this._initPromise = new Promise(function(resolve, reject) {
    try {
      var backend = loadNativeAddon();
      if (!backend) {
        try {
          backend = require('./load-wasm.js')();
        } catch (e2) {
          throw new Error('elk-layout: Could not load native addon or WASM module.');
        }
      }
      self._backend = backend;
      resolve(backend);
    } catch (err) {
      self._initPromise = null;
      reject(err);
    }
  });
  return this._initPromise;
};

FakeWorker.prototype.postMessage = function(msg) {
  var self = this;
  setTimeout(function() {
    self._ensureBackend().then(function(backend) {
      self._handleMessage(backend, msg);
    }).catch(function(err) {
      if (self.onmessage) {
        self.onmessage({ data: { id: msg.id, error: convertError(err) } });
      }
    });
  }, 0);
};

FakeWorker.prototype._handleMessage = function(backend, msg) {
  var result;
  try {
    result = handleCommand(backend, msg);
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

// --- Command handling (shared between Web Worker and FakeWorker) ---

var workerBinaryCodec = null;
if (typeof require === 'function') {
  try {
    workerBinaryCodec = require('./binary-codec.js');
  } catch (e) {}
}
var workerTextEncoder = typeof TextEncoder !== 'undefined' ? new TextEncoder() : null;
var workerTextDecoder = typeof TextDecoder !== 'undefined' ? new TextDecoder('utf-8') : null;
var workerEmptyOptionsUtf8 = workerTextEncoder ? workerTextEncoder.encode('{}') : null;
var WORKER_BYTES_MIN_LEN = 256;

var workerWasmMemCache = typeof WeakMap !== 'undefined' ? new WeakMap() : null;
function getWorkerWasmMemory(backend) {
  if (backend._cachedMemory) return backend._cachedMemory;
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
      var optionsJson = serializeOptions(msg.layoutOptions);
      if (optionsJson === '{}' && workerBinaryCodec && workerBinaryCodec.supportsBinary(backend)) {
        var binResult = workerBinaryCodec.tryLayoutBinary(backend, msg.graph);
        if (binResult !== undefined) {
          return binResult;
        }
      }
      var graphJson = JSON.stringify(msg.graph);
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

// --- Worker mode ---

// Detect Node.js worker_threads (parentPort is available when running as a worker thread)
var _parentPort = null;
try {
  var _wt = require('worker_threads');
  if (!_wt.isMainThread && _wt.parentPort) {
    _parentPort = _wt.parentPort;
  }
} catch (e) { /* not in Node.js or not a worker thread */ }

if (_parentPort) {
  // Node.js worker_threads — use require-based backend loading and parentPort
  var nodeBackend = loadNativeAddon();
  if (!nodeBackend) {
    try {
      nodeBackend = require('./load-wasm.js')();
    } catch (e2) {
      // Will report error when messages arrive
    }
  }

  _parentPort.on('message', function(msg) {
    if (!nodeBackend) {
      _parentPort.postMessage({ id: msg.id, error: { message: 'elk-layout: Could not load backend in worker.' } });
      return;
    }
    try {
      var result = handleCommand(nodeBackend, msg);
      _parentPort.postMessage({ id: msg.id, data: result });
    } catch (err) {
      _parentPort.postMessage({ id: msg.id, error: convertError(err) });
    }
  });
} else if (isWebWorker) {
  // Pure browser Web Worker — lazy, retryable WASM init via dynamic import
  var wasmBackend = null;
  var wasmReady;

  var getWasm = function() {
    if (wasmBackend) {
      return Promise.resolve(wasmBackend);
    }
    if (!wasmReady) {
      wasmReady = import('../dist/wasm/org_eclipse_elk_wasm.js').then(function(module) {
        if (module.default && typeof module.default === 'function') {
          return Promise.resolve(module.default()).then(function() {
            wasmBackend = module;
            return module;
          });
        }
        wasmBackend = module;
        return module;
      }).catch(function(err) {
        wasmReady = undefined;
        throw err;
      });
    }
    return wasmReady;
  };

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
