'use strict';

var binaryCodec = require('./binary-codec.js');

/**
 * ELK layout API — elkjs-compatible interface backed by elk-rs (WASM/native).
 *
 * Supports two modes:
 *  - Worker mode: workerUrl or workerFactory provided → delegates to a Web Worker / worker_threads
 *  - Direct mode: neither provided → calls the backend synchronously and wraps in a Promise
 */
function serializeLayoutOptions(layoutOptions) {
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

class ELK {

  constructor({
    defaultLayoutOptions = {},
    // Compatibility hint; the Rust backend retains all compiled Java algorithms.
    algorithms = [
      'layered',
      'stress',
      'mrtree',
      'radial',
      'force',
      'disco',
      'sporeOverlap',
      'sporeCompaction',
      'rectpacking'
    ],
    workerFactory,
    workerUrl,
    // elk-rs direct mode: backend object with layout_json, known_layout_algorithms, etc.
    backend
  } = {}) {
    this.defaultLayoutOptions = defaultLayoutOptions;
    this.initialized = false;

    // Direct mode: backend provided, no worker
    if (backend && typeof workerUrl === 'undefined' && typeof workerFactory === 'undefined') {
      this.backend = backend;
      this.initialized = true;
      return;
    }

    // Worker mode (elkjs-compatible)
    if (typeof workerUrl === 'undefined' && typeof workerFactory === 'undefined') {
      throw new Error("Cannot construct an ELK without both 'workerUrl' and 'workerFactory'.");
    }
    let factory = workerFactory;
    if (typeof workerUrl !== 'undefined' && typeof workerFactory === 'undefined') {
      factory = function(url) { return new Worker(url); };
    }

    let worker = factory(workerUrl);
    if (typeof worker.postMessage !== 'function') {
      throw new TypeError("Created worker does not provide"
        + " the required 'postMessage' function.");
    }

    this.worker = new PromisedWorker(worker);

    // Register algorithms
    this.worker.postMessage({
      cmd: 'register',
      algorithms: algorithms
    })
      .then((r) => this.initialized = true)
      .catch(console.error);
  }

  layout(graph, options) {
    if (!graph) {
      return Promise.reject(new Error("Missing mandatory parameter 'graph'."));
    }
    const opts = options || {};
    const layoutOptions = opts.layoutOptions !== undefined ? opts.layoutOptions : this.defaultLayoutOptions;
    const logging = opts.logging !== undefined ? opts.logging : false;
    const measureExecutionTime = opts.measureExecutionTime !== undefined ? opts.measureExecutionTime : false;

    // Direct mode
    if (this.backend) {
      try {
        const optionsJson = serializeLayoutOptions(layoutOptions);
        if (optionsJson === '{}' && binaryCodec.supportsBinary(this.backend)) {
          const binResult = binaryCodec.tryLayoutBinary(this.backend, graph);
          if (binResult !== undefined) {
            return Promise.resolve(binResult);
          }
        }
        const graphJson = JSON.stringify(graph);
        const resultJson = this.backend.layout_json(graphJson, optionsJson);
        if (typeof resultJson === 'string') {
          return Promise.resolve(JSON.parse(resultJson));
        }
        return Promise.resolve(resultJson).then(JSON.parse);
      } catch (err) {
        return Promise.reject(err);
      }
    }

    // Worker mode
    return this.worker.postMessage({
      cmd: 'layout',
      graph: graph,
      layoutOptions: layoutOptions,
      options: {
        logging: logging,
        measureExecutionTime: measureExecutionTime,
      }
    });
  }

  knownLayoutAlgorithms() {
    if (this.backend) {
      try {
        return Promise.resolve(this.backend.known_layout_algorithms()).then(JSON.parse);
      } catch (err) {
        return Promise.reject(err);
      }
    }
    return this.worker.postMessage({ cmd: 'algorithms' });
  }

  knownLayoutOptions() {
    if (this.backend) {
      try {
        return Promise.resolve(this.backend.known_layout_options()).then(JSON.parse);
      } catch (err) {
        return Promise.reject(err);
      }
    }
    return this.worker.postMessage({ cmd: 'options' });
  }

  knownLayoutCategories() {
    if (this.backend) {
      try {
        return Promise.resolve(this.backend.known_layout_categories()).then(JSON.parse);
      } catch (err) {
        return Promise.reject(err);
      }
    }
    return this.worker.postMessage({ cmd: 'categories' });
  }

  terminateWorker() {
    if (this.worker) {
      this.worker.terminate();
    }
  }

}

class PromisedWorker {

  constructor(worker) {
    if (worker === undefined) {
      throw new Error("Missing mandatory parameter 'worker'.");
    }
    this.resolvers = {};
    this.worker = worker;
    this.worker.onmessage = (answer) => {
      setTimeout(() => {
        this.receive(this, answer);
      }, 0);
    };
  }

  postMessage(msg) {
    let id = this.id || 0;
    this.id = id + 1;
    msg.id = id;
    let self = this;
    return new Promise(function(resolve, reject) {
      self.resolvers[id] = function(err, res) {
        if (err) {
          reject(err);
        } else {
          resolve(res);
        }
      };
      try {
        self.worker.postMessage(msg);
      } catch (err) {
        delete self.resolvers[id];
        reject(err);
      }
    });
  }

  receive(self, answer) {
    let json = answer.data;
    let resolver = self.resolvers[json.id];
    if (resolver) {
      delete self.resolvers[json.id];
      if (json.error) {
        resolver(json.error);
      } else {
        resolver(null, json.data);
      }
    }
  }

  terminate() {
    if (this.worker) {
      this.worker.terminate();
    }
  }

}

// Support both CJS and ESM
if (typeof module !== 'undefined' && module.exports) {
  module.exports = ELK;
  module.exports.default = ELK;
}
if (typeof exports !== 'undefined') {
  exports.default = ELK;
}
