'use strict';

/**
 * A layout that fails in the WASM module ends in a trap (the Rust code aborts on a
 * panic), and a graph that is too deep ends in a stack overflow. Neither runs the
 * rest of the Rust code: the memory of the failed layout stays allocated, a
 * `RefCell` borrowed there stays borrowed, the shadow stack pointer stays where the
 * failing call was, and a stack overflow can stop the allocator in the middle of an
 * update. Before, each error kept about 4 KB of the 1 MiB stack, and after a few
 * hundred errors (or one graph that is too deep) every later call of the instance
 * failed.
 *
 * `guardWasmStack` returns an object with the functions of `wasm`. When a call
 * ends in a trap (`RuntimeError`) or a stack overflow (`RangeError`, or
 * `InternalError` in Firefox), the object has the glue replace its instance with a
 * new one. So it does after any other exception that left the stack pointer away
 * from where it is between calls: one that passed through WASM code, which then did
 * not finish either. The `Error` that the Rust code returns for a failed layout, and
 * a `TypeError` of the glue before the call reaches WASM, keep the instance.
 *
 * The glue keeps the instance and the state of its replacement, so that all
 * objects over one glue module see them (`scripts/patch-wasm-glue.js` adds them to
 * the generated glue): `__elk_reinstantiate(synchronous)` creates the new
 * instance, `__elk_replacing()` is the promise of an instance that is being created
 * asynchronously, else null, and `__elk_memory()` is the memory of the current
 * instance; `__elk_failed()` is true while the instance is one in which a call
 * failed, `__elk_stack_top()` is the stack pointer between calls, read when the
 * first instance had started, and `__elk_failure()` (optional) is why the last
 * replacement failed, given as the `cause` of the errors that say so. The object keeps no reference to an instance, so that an instance that
 * was replaced can be collected. When a replacement fails, the next call tries
 * again, and throws an `Error` while the instance is still the failed one;
 * `whenReady` waits for such a second try once. The web glue creates the new instance
 * asynchronously unless `synchronous` is set (a browser may refuse to create a
 * large instance synchronously on the main thread), and keeps the old instance
 * until then. Meanwhile `__elk_recovering` is a promise of the object, and a call
 * throws an `Error`: call through `whenReady`. A module without these functions
 * (glue that `scripts/patch-wasm-glue.js` did not patch) keeps its instance and
 * only gets its stack pointer (`__stack_pointer`, exported through
 * `wasm_exports()`) set back: that does not release a `RefCell` that the failed
 * call borrowed, and such a module can still fail on every later call.
 *
 * `_cachedMemory` and `wasm_memory()` are the memory of the current instance,
 * without a call into WASM. Read it after the first call of an operation, which may
 * replace an instance whose replacement failed, and do not keep it, or views of it,
 * after a call that failed, except in a `WeakMap` keyed by the memory. Guard the
 * module that the glue cannot replace right after it is initialized, before any
 * call: the stack pointer of that moment is taken as the one between calls. A
 * module with neither export is returned unchanged.
 *
 * `elk-worker.js` and `elk-worker.browser.js` have copies of `guardWasmStack` and
 * `whenReady`: they can load without a module system.
 */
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

module.exports = guardWasmStack;
module.exports.whenReady = whenReady;
