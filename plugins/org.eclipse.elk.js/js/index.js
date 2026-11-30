'use strict';

/**
 * @openedges/elk-layout (elk-rs) Node.js entry point.
 *
 * Tries to load the native addon first, then falls back to WASM.
 * Unlike elkjs, works without a Worker by default (direct mode).
 * Worker mode is available via workerUrl/workerFactory.
 */
var ELK = require('./elk-api.js');

var _isMuslCached = null;

function isMusl() {
  if (_isMuslCached !== null) {
    return _isMuslCached;
  }
  try {
    var report = process.report && process.report.getReport && process.report.getReport();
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

function loadBackend() {
  var triple = platformTriple();

  // 1. Try platform-specific NAPI package (installed via optionalDependencies)
  if (triple) {
    try {
      return require('@openedges/elk-layout-' + triple);
    } catch (e) {
      // Platform package not installed
    }
  }

  // 2. Try local .node file (dev/build with --platform flag)
  if (triple) {
    try {
      return require('../dist/elk-layout.' + triple + '.node');
    } catch (e) {
      // Platform-specific local addon not available
    }
  }

  // 3. Try generic local .node file (dev/build without --platform flag)
  try {
    return require('../dist/elk-layout.node');
  } catch (e) {
    // Generic local addon not available
  }

  // 4. Fall back to WASM (Node.js compatible build)
  try {
    return require('./load-wasm.js')();
  } catch (e) {
    // WASM not available either
  }

  throw new Error(
    'elk-layout: Could not load native addon or WASM module.\n'
    + 'Ensure the package was installed correctly.'
  );
}

class ELKNode extends ELK {
  constructor(options = {}) {
    var optionsClone = Object.assign({}, options);

    // If user explicitly requested a worker
    if (options.workerUrl) {
      var workerThreadsExist = false;
      try {
        require('worker_threads');
        workerThreadsExist = true;
      } catch (e) { }

      if (workerThreadsExist) {
        var NodeWorker = require('worker_threads').Worker;
        optionsClone.workerFactory = function(url) {
          var worker = new NodeWorker(url);
          // Adapt worker_threads API to Web Worker API for PromisedWorker
          // worker_threads uses .on('message', data) instead of .onmessage({data})
          worker.on('message', function(data) {
            if (typeof worker.onmessage === 'function') {
              worker.onmessage({ data: data });
            }
          });
          worker.on('error', function(err) {
            if (typeof worker.onerror === 'function') {
              worker.onerror(err);
            }
          });
          return worker;
        };
      } else {
        console.warn("Worker requested but 'worker_threads' is not available.\n"
          + "Pass your own 'workerFactory' to ELK's constructor.\n"
          + "... Falling back to non-worker version.");
      }
    }

    // If no backend or worker requested yet, try direct mode (native/WASM)
    if (!optionsClone.backend && !optionsClone.workerFactory && !optionsClone.workerUrl) {
      optionsClone.backend = loadBackend();
    } else if (!optionsClone.backend && !optionsClone.workerFactory && optionsClone.workerUrl) {
      // workerUrl provided but no workerFactory and worker_threads not available
      var FakeWorker = require('./elk-worker.js').Worker;
      optionsClone.workerFactory = function(_url) { return new FakeWorker(); };
    }

    super(optionsClone);
  }
}

Object.defineProperty(module.exports, "__esModule", { value: true });
module.exports = ELKNode;
ELKNode.default = ELKNode;
