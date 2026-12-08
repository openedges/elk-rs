#!/usr/bin/env node
'use strict';

// Adds `__elk_reinstantiate` to the glue that wasm-pack generates in `dist/wasm` (web target) and
// `dist/wasm-node` (nodejs target).
//
// A layout that fails in the WASM build ends in a trap (`panic = "abort"`), and a graph that is
// too deep ends in a stack overflow of the JS engine. Neither runs the rest of the Rust code: the
// memory of the failed layout stays allocated, a `RefCell` borrowed there stays borrowed, and a
// stack overflow can stop the allocator in the middle of an update. `js/wasm-stack-guard.js`
// therefore replaces the instance after such an error. The glue keeps its instance in a variable
// of its own module, so only code in that module can replace it.
//
// Usage: node scripts/patch-wasm-glue.js <dist directory>
// The script fails when the glue does not have the expected shape (a new wasm-bindgen version):
// then this script must be updated.

var fs = require('fs');
var path = require('path');

var MARKER = '// Added by scripts/patch-wasm-glue.js';

// The memory-view caches of the glue (`cachedUint8ArrayMemory0`, ...). A new instance has a new
// memory, so they must not keep views of the old one.
function memoryCaches(text) {
  var names = [];
  var pattern = /^let (cached\w*Memory0) = null;$/gm;
  var match;
  while ((match = pattern.exec(text)) !== null) {
    names.push(match[1]);
  }
  return names;
}

// Module state of the glue that a new instance does not need reset: the text codecs, the length of
// the last string passed, the module, the instance and how it was read. Anything else, such as a
// `FinalizationRegistry` of exported Rust objects or the object table of a build without reference
// types (`heap_next`), would belong to the old instance: then this script must be updated.
var KNOWN_STATE = [
  'cachedTextDecoder', 'MAX_SAFARI_DECODE_BYTES', 'numBytesDecoded', 'cachedTextEncoder',
  'WASM_VECTOR_LEN', 'wasmModule', 'wasm', 'wasmPath', 'wasmBytes',
];

function unknownState(text) {
  var names = [];
  var pattern = /^(?:let|const|var) ([^=;]+)/gm;
  var match;
  while ((match = pattern.exec(text)) !== null) {
    match[1].split(',').forEach(function(name) {
      name = name.trim();
      if (!/^cached\w*Memory0$/.test(name) && KNOWN_STATE.indexOf(name) < 0) {
        names.push(name);
      }
    });
  }
  if (text.indexOf('FinalizationRegistry') >= 0) {
    names.push('FinalizationRegistry');
  }
  return names.map(function(name) {
    return 'no module state but the known one, found ' + name;
  });
}

var FINALIZE_END = '    wasm.__wbindgen_start();\n    return wasm;\n}\n';
var FINALIZE_END_EDITED = '    wasm.__wbindgen_start();\n    elkRecordStackTop();\n    return wasm;\n}\n';

function resetCaches(text) {
  return memoryCaches(text).map(function(name) { return name + ' = null;'; }).join(' ');
}

// The glue keeps the instance and the state of its replacement, so that every guard over one glue
// module sees them: `__elk_reinstantiate(synchronous)` creates a new instance, `__elk_replacing()`
// is the promise of an instance that is being created asynchronously, else null, `__elk_failed()`
// is true while the instance is one in which a call failed (a replacement is running or failed),
// `__elk_memory()` is the memory of the current instance, `__elk_stack_top()` is the stack
// pointer between calls, read when the first instance has started (the same in every instance),
// and `__elk_failure()` is why the last replacement failed, until one succeeds.
var PATCHES = [
  {
    file: 'wasm/org_eclipse_elk_wasm.js',
    expect: [
      'let wasmModule, wasm;',
      'function __wbg_get_imports() {',
      'const ret = wasm.memory;',
      'function __wbg_finalize_init(instance, module) {\n    wasm = instance.exports;\n    wasmModule = module;',
      'export { initSync, __wbg_init as default };',
    ],
    // `__wbg_finalize_init` records the stack pointer between calls when an instance has started.
    edit: function(text) {
      var start = text.indexOf('function __wbg_finalize_init(instance, module) {');
      var end = text.indexOf('\n}\n', start) + 3;
      var finalize = text.slice(start, end);
      if (finalize.endsWith(FINALIZE_END_EDITED)) {
        return text;
      }
      if (!finalize.endsWith(FINALIZE_END)) {
        throw new Error('__wbg_finalize_init does not end with ' + JSON.stringify(FINALIZE_END));
      }
      return text.slice(0, end - FINALIZE_END.length) + FINALIZE_END_EDITED + text.slice(end);
    },
    check: function(text) {
      // `__wbg_finalize_init` must reset every memory-view cache.
      var start = text.indexOf('function __wbg_finalize_init(instance, module) {');
      var finalize = text.slice(start, text.indexOf('\n}\n', start));
      var missing = memoryCaches(text).filter(function(name) {
        return finalize.indexOf('    ' + name + ' = null;') < 0;
      }).map(function(name) { return name + ' = null; in __wbg_finalize_init'; });
      if (finalize.indexOf('    wasm.__wbindgen_start();') < 0) {
        missing.push('wasm.__wbindgen_start(); in __wbg_finalize_init');
      }
      if (!(finalize + '\n}\n').endsWith(FINALIZE_END)
          && !(finalize + '\n}\n').endsWith(FINALIZE_END_EDITED)) {
        missing.push(JSON.stringify(FINALIZE_END) + ' at the end of __wbg_finalize_init');
      }
      return missing.concat(unknownState(text));
    },
    // Asynchronous unless `synchronous` is set: a browser may refuse `new WebAssembly.Instance`
    // of a large module on the main thread. The old instance stays until the new one has started,
    // so the initialization function does not start another one meanwhile, and stays when the new
    // one cannot start. A second call while the first one runs returns the same promise.
    code: function(text) {
      return [
        '',
        MARKER + ': a new instance of the module, after a trap.',
        'let elkReplacing = null;',
        'let elkFailed = false;',
        'let elkAttempt = 0;',
        'let elkStackTop = null;',
        'let elkFailure;',
        'function elkRecordStackTop() {',
        '    if (elkStackTop === null && wasm.__stack_pointer) {',
        '        elkStackTop = wasm.__stack_pointer.value;',
        '    }',
        '}',
        'function elkStart(instance) {',
        '    const previous = wasm;',
        '    try {',
        '        __wbg_finalize_init(instance, wasmModule);',
        '    } catch (error) {',
        '        wasm = previous;',
        '        ' + resetCaches(text),
        '        throw error;',
        '    }',
        '    elkFailed = false;',
        '    elkFailure = undefined;',
        '    return wasm;',
        '}',
        'export function __elk_reinstantiate(synchronous) {',
        '    elkFailed = true;',
        '    if (synchronous) {',
        '        let started;',
        '        try {',
        '            started = elkStart(new WebAssembly.Instance(wasmModule, __wbg_get_imports()));',
        '        } catch (error) {',
        '            elkFailure = error;',
        '            throw error;',
        '        }',
        '        // A replacement that is still running is not started when it ends, and none waits for it.',
        '        elkAttempt += 1;',
        '        elkReplacing = null;',
        '        return started;',
        '    }',
        '    if (elkReplacing === null) {',
        '        const attempt = ++elkAttempt;',
        '        const replacing = WebAssembly.instantiate(wasmModule, __wbg_get_imports())',
        '            .then((instance) => attempt === elkAttempt ? elkStart(instance) : wasm)',
        '            .catch((error) => {',
        '                if (attempt === elkAttempt) {',
        '                    elkFailure = error;',
        '                }',
        '                throw error;',
        '            })',
        '            .finally(() => {',
        '                if (elkReplacing === replacing) {',
        '                    elkReplacing = null;',
        '                }',
        '            });',
        '        elkReplacing = replacing;',
        '    }',
        '    return elkReplacing;',
        '}',
        'export function __elk_replacing() { return elkReplacing; }',
        'export function __elk_failed() { return elkFailed; }',
        'export function __elk_memory() { return wasm.memory; }',
        'export function __elk_stack_top() { return elkStackTop; }',
        'export function __elk_failure() { return elkFailure; }',
        '',
      ].join('\n');
    },
  },
  {
    file: 'wasm-node/org_eclipse_elk_wasm.js',
    expect: [
      'let cachedUint8ArrayMemory0 = null;',
      'const wasmModule = new WebAssembly.Module(wasmBytes);',
      'let wasm = new WebAssembly.Instance(wasmModule, __wbg_get_imports()).exports;\nwasm.__wbindgen_start();',
      'const ret = wasm.memory;',
    ],
    check: unknownState,
    // Synchronous. The old instance stays when the new one cannot start.
    code: function(text) {
      var reset = resetCaches(text);
      return [
        '',
        MARKER + ': a new instance of the module, after a trap.',
        'let elkFailed = false;',
        'let elkFailure;',
        'exports.__elk_reinstantiate = function() {',
        '    elkFailed = true;',
        '    let instance;',
        '    try {',
        '        instance = new WebAssembly.Instance(wasmModule, __wbg_get_imports()).exports;',
        '    } catch (error) {',
        '        elkFailure = error;',
        '        throw error;',
        '    }',
        '    const previous = wasm;',
        '    wasm = instance;',
        '    ' + reset,
        '    try {',
        '        wasm.__wbindgen_start();',
        '    } catch (error) {',
        '        wasm = previous;',
        '        ' + reset,
        '        elkFailure = error;',
        '        throw error;',
        '    }',
        '    elkFailed = false;',
        '    elkFailure = undefined;',
        '    return wasm;',
        '};',
        'exports.__elk_replacing = function() { return null; };',
        'exports.__elk_failed = function() { return elkFailed; };',
        'exports.__elk_memory = function() { return wasm.memory; };',
        '// The first instance has just started.',
        'const elkStackTop = wasm.__stack_pointer ? wasm.__stack_pointer.value : null;',
        'exports.__elk_stack_top = function() { return elkStackTop; };',
        'exports.__elk_failure = function() { return elkFailure; };',
        '',
      ].join('\n');
    },
  },
];

// The declarations of the functions above, for TypeScript users of the glue. A build without
// declarations (`wasm-pack --no-typescript`) has no such file.
function declarations(web) {
  return function() {
    return [
      '',
      MARKER + ': a new instance of the module, after a trap.',
      web
        ? 'export function __elk_reinstantiate(synchronous?: boolean): Promise<InitOutput> | InitOutput;'
        : 'export function __elk_reinstantiate(): unknown;',
      web
        ? 'export function __elk_replacing(): Promise<InitOutput> | null;'
        : 'export function __elk_replacing(): null;',
      'export function __elk_failed(): boolean;',
      'export function __elk_memory(): WebAssembly.Memory;',
      'export function __elk_stack_top(): number | null;',
      'export function __elk_failure(): unknown;',
      '',
    ].join('\n');
  };
}
PATCHES.push({
  file: 'wasm/org_eclipse_elk_wasm.d.ts',
  optional: true,
  expect: ['export function layout_json(', 'export interface InitOutput'],
  check: function() { return []; },
  code: declarations(true),
}, {
  file: 'wasm-node/org_eclipse_elk_wasm.d.ts',
  optional: true,
  expect: ['export function layout_json('],
  check: function() { return []; },
  code: declarations(false),
});

function main() {
  var dist = process.argv[2];
  if (!dist) {
    console.error('usage: patch-wasm-glue.js <dist directory>');
    process.exit(2);
  }
  // Check every file before writing any, so that a failure leaves `dist` as it was.
  var failed = false;
  var results = PATCHES.map(function(patch) {
    var file = path.join(dist, patch.file);
    if (!fs.existsSync(file)) {
      if (!patch.optional) {
        console.error('missing wasm-bindgen glue: ' + file);
        failed = true;
      }
      return null;
    }
    var text = fs.readFileSync(file, 'utf8');
    // Run again on the same files, the script replaces its earlier code.
    var earlier = text.indexOf('\n' + MARKER);
    if (earlier >= 0) {
      text = text.slice(0, earlier);
    }
    var missing = patch.expect.filter(function(part) { return text.indexOf(part) < 0; })
      .map(function(part) { return JSON.stringify(part); })
      .concat(patch.check(text));
    if (missing.length > 0) {
      console.error('unexpected wasm-bindgen glue in ' + file + ', missing:\n  '
        + missing.join('\n  '));
      failed = true;
      return null;
    }
    var body = patch.edit ? patch.edit(text) : text;
    return { file: file, text: body.replace(/\n*$/, '\n') + patch.code(text) };
  });
  if (failed) {
    process.exit(1);
  }
  results.forEach(function(result) {
    if (!result) {
      return;
    }
    fs.writeFileSync(result.file, result.text);
    console.log('patched: ' + result.file);
  });
}

main();
