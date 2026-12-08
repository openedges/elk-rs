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

// A copy of `wasm-stack-guard.js` (see there), as a browser Web Worker loads this script without
// `require`. After a layout that ends in a trap, this replaces the instance of the module with a
// new one.
function guardWasmStack(wasm, synchronous) {
  if (!wasm || typeof wasm !== 'object') {
    return wasm;
  }
  var replaceable = typeof wasm.__elk_reinstantiate === 'function'
    && typeof wasm.__elk_replacing === 'function'
    && typeof wasm.__elk_failed === 'function'
    && typeof wasm.__elk_memory === 'function'
    && typeof wasm.__elk_stack_top === 'function';
  var depth = 0;
  var guarded = {};

  function stackPointer() {
    var exports = typeof wasm.wasm_exports === 'function' ? wasm.wasm_exports() : null;
    var pointer = exports ? exports.__stack_pointer : null;
    return pointer && typeof pointer.value === 'number' ? pointer : null;
  }

  // Not read from a module that the glue can replace: no call into an instance that may be one
  // in which a call failed.
  var pointer = replaceable ? null : stackPointer();
  if (!replaceable && !pointer) {
    return wasm;
  }
  // The stack pointer between calls, the same in every instance of the module: from the glue,
  // which reads it when the first instance has started (also after this object was made), else
  // from the instance now.
  var top = replaceable ? null : pointer.value;
  function stackTop() {
    return replaceable ? wasm.__elk_stack_top() : top;
  }
  // A module without `__elk_reinstantiate` keeps its instance.
  var memory = replaceable || typeof wasm.wasm_memory !== 'function' ? null : wasm.wasm_memory();

  function replacing() {
    var promise = replaceable ? wasm.__elk_replacing() : null;
    return promise && typeof promise.then === 'function' ? promise : null;
  }

  // Whether a call that threw left the stack pointer away from where it is between calls: the
  // Rust code did not finish. So it is when the instance cannot even be asked.
  function stackMoved() {
    try {
      var current = replaceable ? stackPointer() : pointer;
      var between = stackTop();
      return current !== null && between !== null && current.value !== between;
    } catch (error) {
      return true;
    }
  }

  // With `now`, also while the glue creates a new instance asynchronously: a synchronous one
  // supersedes that.
  function recover(now) {
    if (!replaceable) {
      pointer.value = top;
      return;
    }
    if (replacing() && !now) {
      return;
    }
    // When the glue cannot create a new instance, it keeps the old one, and `__elk_failed()`
    // stays true.
    try {
      var result = wasm.__elk_reinstantiate(synchronous === true);
      if (result && typeof result.then === 'function') {
        result.then(null, function() {});
      }
    } catch (error) {
      // As above.
    }
  }

  // Why the glue could not create a new instance, for the errors that say so (`cause`): from the
  // glue, so that every object over it gives the same one.
  function replaceFailure() {
    return typeof wasm.__elk_failure === 'function' ? wasm.__elk_failure() : undefined;
  }

  // Before a call: not on an instance in which a call failed.
  function checkInstance() {
    if (!replaceable) {
      return;
    }
    var retrying = false;
    var cause;
    if (synchronous === true && replacing()) {
      // Another object over the glue is creating a new instance asynchronously, and this one cannot
      // wait for it: it creates one now.
      recover(true);
      if (wasm.__elk_failed()) {
        throw notReplaced();
      }
    }
    if (!replacing() && wasm.__elk_failed()) {
      // A replacement failed: try again.
      cause = replaceFailure();
      recover();
      retrying = true;
    }
    if (replacing()) {
      var error = new Error(retrying
        ? 'The WASM module could not be replaced after a failed layout; trying again.'
        : 'The WASM module is being replaced after a failed layout; wait for __elk_recovering.');
      // For `whenReady`.
      error.elkRetrying = retrying;
      if (cause !== undefined) {
        error.cause = cause;
      }
      throw error;
    }
    if (wasm.__elk_failed()) {
      throw notReplaced();
    }
  }

  function notReplaced() {
    var error = new Error('The WASM module could not be replaced after a failed layout.');
    var cause = replaceFailure();
    if (cause !== undefined) {
      error.cause = cause;
    }
    return error;
  }

  function guardedObject() {
    return guarded;
  }

  // Whether a call that threw stopped WASM code in the middle. By name, as the glue may run in
  // another realm. A stack overflow in WASM need not move the stack pointer (a graph nested
  // 20,000 levels deep left it where it was), so every `RangeError` counts: one that the glue
  // throws after the Rust code finished (a result longer than a string can be) only costs a
  // new instance.
  function stoppedWasm(error) {
    var name = error && error.name;
    if (name === 'RuntimeError' || name === 'RangeError' || name === 'InternalError') {
      return true;
    }
    return stackMoved();
  }

  Object.defineProperty(guarded, '_cachedMemory', {
    get: function() {
      return replaceable ? wasm.__elk_memory() : memory;
    },
  });
  Object.defineProperty(guarded, '__elk_recovering', {
    get: function() {
      var promise = replacing();
      return promise ? promise.then(guardedObject, guardedObject) : null;
    },
  });
  Object.keys(wasm).forEach(function(name) {
    var value = wasm[name];
    if (name === '_cachedMemory' || name === '__elk_recovering') {
      return;
    }
    if (typeof value !== 'function' || name === 'default' || name === 'initSync'
        || name.indexOf('__elk_') === 0) {
      guarded[name] = value;
      return;
    }
    if (name === 'wasm_memory' && (replaceable || memory)) {
      // The memory of the current instance, without a call into it. Marked, so that a caller
      // given a copy of this object does not keep the memory (`binary-codec.js`).
      var currentMemory = function() {
        return replaceable ? wasm.__elk_memory() : memory;
      };
      currentMemory.elkCurrentMemory = true;
      guarded[name] = currentMemory;
      return;
    }
    guarded[name] = function() {
      if (depth === 0) {
        checkInstance();
      }
      depth++;
      try {
        return value.apply(wasm, arguments);
      } catch (error) {
        // Only between calls: a nested call must not replace the instance of the outer one.
        if (depth === 1 && stoppedWasm(error)) {
          recover();
        }
        throw error;
      } finally {
        depth--;
      }
    };
  });
  return guarded;
}

// The promise of the new instance that the guard of `backend` waits for, else null: also for a
// copy of the guarded object, which has no `__elk_recovering` (not enumerable), from the glue.
function recovering(backend) {
  var pending = backend && backend.__elk_recovering;
  if (pending === undefined && backend && typeof backend.__elk_replacing === 'function') {
    var replacing = backend.__elk_replacing();
    pending = replacing ? replacing.then(null, function() {}) : null;
  }
  return pending || null;
}

// Calls `fn(backend)` when the guard of `backend` is not waiting for a new instance. It checks
// again after each wait, as a call that waited with it may have failed again. When the new
// instance could not be created and `fn` started a second try, it waits for that once and calls
// `fn` again. `fn` must throw the errors of the guard, not catch them.
function whenReady(backend, fn, retried) {
  var pending = recovering(backend);
  if (pending) {
    return pending.then(function() {
      return whenReady(backend, fn, retried);
    });
  }
  if (retried) {
    if (typeof backend.__elk_failed === 'function' && backend.__elk_failed()) {
      // The second try failed as well, and a call would start a third one; the next call does.
      var failed = new Error('The WASM module could not be replaced after a failed layout.');
      var cause = typeof backend.__elk_failure === 'function' ? backend.__elk_failure() : undefined;
      if (cause !== undefined) {
        failed.cause = cause;
      }
      throw failed;
    }
    try {
      return fn(backend);
    } catch (error) {
      if (error && error.elkRetrying === true) {
        // The second try failed as well; the next call tries again.
        var failed = new Error('The WASM module could not be replaced after a failed layout.');
        if (error.cause !== undefined) {
          failed.cause = error.cause;
        }
        throw failed;
      }
      throw error;
    }
  }
  try {
    return fn(backend);
  } catch (error) {
    if (error && error.elkRetrying === true && recovering(backend)) {
      return whenReady(backend, fn, true);
    }
    throw error;
  }
}
var workerTextEncoder = typeof TextEncoder !== 'undefined' ? new TextEncoder() : null;
var workerTextDecoder = typeof TextDecoder !== 'undefined' ? new TextDecoder('utf-8') : null;
var workerEmptyOptionsUtf8 = workerTextEncoder ? workerTextEncoder.encode('{}') : null;
var WORKER_BYTES_MIN_LEN = 256;

// The memory of the current instance: the guard (`wasm-stack-guard.js`) replaces the instance
// after a trap, and its `wasm_memory` reads the memory from the glue without a call into WASM. Read
// it after the first call of an operation, which may replace an instance whose replacement failed.
function getWorkerWasmMemory(backend) {
  return backend._cachedMemory || unguardedMemory(backend);
}

// The memory of a module that the guard returned unchanged: it keeps its instance, so its memory.
var unguardedMemories = typeof WeakMap !== 'undefined' ? new WeakMap() : null;
function unguardedMemory(backend) {
  // A copy of a guarded object: its `wasm_memory` reads the current memory without a call.
  if (backend.wasm_memory.elkCurrentMemory === true) {
    return backend.wasm_memory();
  }
  var mem = unguardedMemories ? unguardedMemories.get(backend) : null;
  if (!mem) {
    mem = backend.wasm_memory();
    if (unguardedMemories) {
      unguardedMemories.set(backend, mem);
    }
  }
  return mem;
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
        var maxBytes = graphJson.length * 3 + optionsJson.length * 3;
        var inPtr = backend.io_input_ptr(maxBytes);
        var mem = getWorkerWasmMemory(backend);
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
    // With why, when the guard could not replace the instance.
    return err.cause && typeof err.cause.message === 'string'
      ? { message: err.message, cause: { message: err.cause.message } }
      : { message: err.message };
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
            wasmBackend = guardWasmStack(module);
            return wasmBackend;
          });
        }
        wasmBackend = guardWasmStack(module);
        return wasmBackend;
      }).catch(function(err) {
        wasmReady = undefined;
        throw err;
      });
    }
    return wasmReady;
  };

  // Runs `msg` on the module and passes `{ id, data }` or `{ id, error }` to `reply`: at once, unless
  // it waits while the guard replaces the instance after a trap (`whenReady`). When the result
  // cannot be sent (a handler fails on it, or it cannot be cloned), the error is sent instead; an
  // error that cannot be sent is thrown, outside the promise when the answer comes after a wait.
  function runMessage(msg, reply) {
    var send = function(answer, later) {
      var sendError;
      try {
        reply(answer);
        return;
      } catch (err) {
        sendError = err;
      }
      if (answer.error === undefined) {
        try {
          reply({ id: msg.id, error: convertError(sendError) });
          return;
        } catch (err) {
          sendError = err;
        }
      }
      if (later) {
        setTimeout(function() { throw sendError; }, 0);
      } else {
        throw sendError;
      }
    };
    var run = function(backend) {
      return whenReady(backend, function(ready) { return handleCommand(ready, msg); });
    };
    var result;
    try {
      result = wasmBackend ? run(wasmBackend) : getWasm().then(run);
    } catch (err) {
      send({ id: msg.id, error: convertError(err) }, false);
      return;
    }
    // `handleCommand` returns parsed JSON, so only a wait gives a promise.
    if (result && typeof result.then === 'function') {
      result.then(function(data) {
        send({ id: msg.id, data: data }, true);
      }, function(err) {
        send({ id: msg.id, error: convertError(err) }, true);
      });
    } else {
      send({ id: msg.id, data: result }, false);
    }
  }

  self.onmessage = function(e) {
    runMessage(e.data, function(reply) {
      self.postMessage(reply);
    });
  };
}

// --- Exports ---

if (typeof module !== 'undefined' && module.exports) {
  Object.defineProperty(module.exports, '__esModule', { value: true });
  module.exports.Worker = FakeWorker;
  module.exports.default = FakeWorker;
}
