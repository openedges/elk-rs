'use strict';

import { describe, it, expect } from 'vitest';
import { createRequire } from 'node:module';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const ELKApi = require('../js/elk-api.js');
const loadWasm = require('../js/load-wasm.js');
const guardWasmStack = require('../js/wasm-stack-guard.js');
const { whenReady } = guardWasmStack;

const here = path.dirname(fileURLToPath(import.meta.url));

// A layout that fails in WASM ends in a trap, which runs none of the rest of the Rust code: the
// shadow stack pointer stayed where the failing call was (about 4 KB of the 1 MiB stack per error,
// all of it for a graph that is too deep), so every call failed after about 300 errors, and the
// memory of the failed layout stayed allocated. `wasm-stack-guard.js` now replaces the instance
// after a trap (`__elk_reinstantiate`, added by `scripts/patch-wasm-glue.js`).

// Fails in the force layout (`Graph must not contain hyperedges.`), which the WASM build reports as
// a trap (`RuntimeError: unreachable`).
const hyperedgeGraph = {
  id: 'root',
  layoutOptions: { 'elk.algorithm': 'force' },
  children: [
    { id: 'a', width: 20, height: 20 },
    { id: 'b', width: 20, height: 20 },
    { id: 'c', width: 20, height: 20 },
  ],
  edges: [{ id: 'e', sources: ['a', 'b'], targets: ['c'] }],
};

const validGraph = {
  id: 'root',
  children: [
    { id: 'a', width: 20, height: 20 },
    { id: 'b', width: 20, height: 20 },
  ],
  edges: [{ id: 'e', sources: ['a'], targets: ['b'] }],
};

function chain(algorithm, length) {
  const children = [];
  const edges = [];
  for (let i = 0; i < length; i++) {
    children.push({ id: `n${i}`, width: 20, height: 20 });
    if (i > 0) {
      edges.push({ id: `e${i}`, sources: [`n${i - 1}`], targets: [`n${i}`] });
    }
  }
  return { id: 'root', layoutOptions: { 'elk.algorithm': algorithm }, children, edges };
}

describe('WASM instance after layout errors', () => {
  const backend = loadWasm();
  const top = backend.wasm_exports().__stack_pointer.value;
  const elkWasm = new ELKApi({ backend });

  it('exports the stack pointer of the module', () => {
    expect(backend.wasm_exports().__stack_pointer).toBeInstanceOf(WebAssembly.Global);
    expect(top).toBeGreaterThan(0);
  });

  it('adds __elk_reinstantiate to the generated glue', () => {
    const nodeGlue = require('../dist/wasm-node/org_eclipse_elk_wasm.js');
    for (const name of ['__elk_reinstantiate', '__elk_replacing', '__elk_failed', '__elk_memory', '__elk_stack_top', '__elk_failure']) {
      expect(typeof nodeGlue[name]).toBe('function');
    }
    const webGlue = fs.readFileSync(path.join(here, '../dist/wasm/org_eclipse_elk_wasm.js'), 'utf8');
    expect(webGlue).toContain('export function __elk_reinstantiate(synchronous) {');
    expect(webGlue).toContain('export function __elk_replacing() {');
    expect(webGlue).toContain('export function __elk_failed() {');
    expect(webGlue).toContain('export function __elk_stack_top() {');
    // With their declarations, for TypeScript users of the glue.
    for (const file of ['wasm/org_eclipse_elk_wasm.d.ts', 'wasm-node/org_eclipse_elk_wasm.d.ts']) {
      const declarations = fs.readFileSync(path.join(here, '../dist', file), 'utf8');
      expect(declarations.match(/export function __elk_\w+/g)).toHaveLength(6);
    }
    expect(nodeGlue.__elk_stack_top()).toBe(top);
    expect(webGlue).toContain('export function __elk_memory() {');
  });

  it('replaces the instance after each failed layout', async () => {
    const expected = await elkWasm.layout(validGraph);
    const graphJson = JSON.stringify(hyperedgeGraph);
    for (let i = 0; i < 400; i++) {
      const memory = backend._cachedMemory;
      expect(() => backend.layout_json(graphJson, '{}')).toThrow(WebAssembly.RuntimeError);
      expect(backend._cachedMemory).not.toBe(memory);
      expect(backend.wasm_exports().__stack_pointer.value).toBe(top);
    }
    await expect(elkWasm.layout(hyperedgeGraph)).rejects.toThrow();
    expect(await elkWasm.layout(validGraph)).toEqual(expected);
  });

  it('releases the memory of a graph that is too deep', async () => {
    const expected = await elkWasm.layout(validGraph);
    // The binary path and the JSON paths (with and without the linear IO buffers). Each failure
    // kept about 45 MiB before.
    await expect(elkWasm.layout(chain('radial', 50000))).rejects.toThrow();
    expect(() => backend.layout_json(JSON.stringify(chain('radial', 50000)), '{}')).toThrow();
    expect(backend._cachedMemory.buffer.byteLength).toBeLessThan(32 * 1024 * 1024);
    expect(backend.wasm_exports().__stack_pointer.value).toBe(top);
    expect(await elkWasm.layout(validGraph)).toEqual(expected);
    expect(JSON.parse(backend.layout_json(JSON.stringify(validGraph), '{}'))).toEqual(expected);
  });

  it('keeps the instance after an error that the Rust code returns', () => {
    const memory = backend._cachedMemory;
    expect(() => backend.layout_json('{', '{}')).toThrow('Failed to parse graph JSON');
    expect(backend._cachedMemory).toBe(memory);
  });

  it('keeps the instance after a TypeError of the glue before the call reaches WASM', () => {
    const memory = backend._cachedMemory;
    expect(() => backend.layout_json(undefined, '{}')).toThrow(TypeError);
    expect(backend._cachedMemory).toBe(memory);
    expect(JSON.parse(backend.layout_json(JSON.stringify(validGraph), '{}')).children).toHaveLength(2);
  });

  it('sets the stack pointer back when the module cannot create a new instance', () => {
    const glue = require('../dist/wasm-node/org_eclipse_elk_wasm.js');
    const module = Object.assign({}, glue);
    delete module.__elk_reinstantiate;
    const guarded = guardWasmStack(module);
    const graphJson = JSON.stringify(hyperedgeGraph);
    try {
      for (let i = 0; i < 400; i++) {
        expect(() => guarded.layout_json(graphJson, '{}')).toThrow(WebAssembly.RuntimeError);
        expect(glue.wasm_exports().__stack_pointer.value).toBe(top);
      }
      expect(JSON.parse(guarded.layout_json(JSON.stringify(validGraph), '{}')).children).toHaveLength(2);
    } finally {
      // The failed layouts stay in this instance: give the other tests a new one.
      glue.__elk_reinstantiate();
    }
  });

  // A module whose glue creates the new instance asynchronously, as the web glue does.
  function asyncModule(fails) {
    const state = { instance: 1, replaced: 0, replacing: null, cannotReplace: 0 };
    state.failed = false;
    state.module = {
      __elk_memory: () => ({ instance: state.instance }),
      __elk_replacing: () => state.replacing,
      __elk_failed: () => state.failed,
      __elk_stack_top: () => null,
      __elk_failure: () => state.failure,
      __elk_reinstantiate: (synchronous) => {
        expect(synchronous).toBe(false);
        state.replaced += 1;
        state.failed = true;
        const cannot = state.cannotReplace > 0;
        state.cannotReplace -= 1;
        state.replacing = new Promise((resolve) => setTimeout(resolve, 1))
          .then(() => {
            if (cannot) {
              state.failure = new RangeError('out of memory');
              throw state.failure;
            }
            state.instance += 1;
            state.failed = false;
            state.failure = undefined;
          })
          .finally(() => { state.replacing = null; });
        return state.replacing;
      },
      layout_json: (graph) => {
        if (fails(state.instance, graph)) {
          throw new WebAssembly.RuntimeError('unreachable');
        }
        return 'laid out ' + graph;
      },
    };
    return state;
  }

  it('makes callers wait for an instance that is created asynchronously', async () => {
    const state = asyncModule((instance) => instance === 1);
    const guarded = guardWasmStack(state.module);
    // Another object over the same glue, as with two `ELK` objects in one page.
    const other = guardWasmStack(state.module);
    // Not copied with the functions (`Object.assign`, spread).
    expect(Object.keys(guarded)).not.toContain('_cachedMemory');
    expect(Object.keys(guarded)).not.toContain('__elk_recovering');
    expect(() => guarded.layout_json('a')).toThrow(WebAssembly.RuntimeError);
    expect(guarded.__elk_recovering).toBeInstanceOf(Promise);
    expect(other.__elk_recovering).toBeInstanceOf(Promise);
    // Until the new instance is there, a call throws an `Error` and starts no second replacement.
    expect(() => guarded.layout_json('b')).toThrow(/being replaced/);
    expect(() => other.layout_json('b')).toThrow(Error);
    expect(state.replaced).toBe(1);
    // A copy of the guarded object has no `__elk_recovering`; `whenReady` waits by the glue.
    const copy = { ...guarded };
    expect(copy.__elk_recovering).toBeUndefined();
    const copied = whenReady(copy, (ready) => ready.layout_json('copy'));
    expect(await guarded.__elk_recovering).toBe(guarded);
    expect(guarded.__elk_recovering).toBe(null);
    expect(await copied).toBe('laid out copy');
    expect(guarded._cachedMemory).toEqual({ instance: 2 });
    expect(other._cachedMemory).toEqual({ instance: 2 });
    expect(guarded.layout_json('c')).toBe('laid out c');
    expect(other.layout_json('d')).toBe('laid out d');
  });

  it('waits again when a call that waited with it fails again', async () => {
    const state = asyncModule((instance, graph) => graph === 'bad');
    const guarded = guardWasmStack(state.module);
    expect(() => guarded.layout_json('bad')).toThrow(WebAssembly.RuntimeError);
    const bad = whenReady(guarded, (ready) => ready.layout_json('bad'));
    const good = whenReady(guarded, (ready) => ready.layout_json('good'));
    await expect(bad).rejects.toThrow(WebAssembly.RuntimeError);
    expect(await good).toBe('laid out good');
    expect(state.replaced).toBe(2);
    expect(whenReady(guarded, (ready) => ready.layout_json('now'))).toBe('laid out now');
  });

  it('waits for a second try when the new instance could not be created', async () => {
    const state = asyncModule((instance, graph) => graph === 'bad');
    state.cannotReplace = 1;
    const guarded = guardWasmStack(state.module);
    expect(() => guarded.layout_json('bad')).toThrow(WebAssembly.RuntimeError);
    // The first replacement fails; the waiting call starts a second one and waits for it.
    expect(await whenReady(guarded, (ready) => ready.layout_json('good'))).toBe('laid out good');
    expect(state.replaced).toBe(2);
    // So does a copy of the guarded object.
    state.cannotReplace = 1;
    expect(() => guarded.layout_json('bad')).toThrow(WebAssembly.RuntimeError);
    expect(await whenReady({ ...guarded }, (ready) => ready.layout_json('good'))).toBe('laid out good');
    expect(state.replaced).toBe(4);
    // A replacement that keeps failing ends in an `Error` after the second try.
    state.cannotReplace = 10;
    expect(() => guarded.layout_json('bad')).toThrow(WebAssembly.RuntimeError);
    const failure = await whenReady(guarded, (ready) => ready.layout_json('good')).catch((error) => error);
    expect(failure.message).toBe('The WASM module could not be replaced after a failed layout.');
    // With the reason.
    expect(failure.cause).toBeInstanceOf(RangeError);
    // The one after the trap and the second try; the next call tries again.
    expect(state.replaced).toBe(6);
  });

  it('tries again when the glue could not create a new instance', () => {
    let fails = 2;
    let instance = 1;
    let failed = false;
    let replaceError;
    const module = {
      __elk_memory: () => ({ instance }),
      __elk_replacing: () => null,
      __elk_failed: () => failed,
      __elk_stack_top: () => null,
      __elk_failure: () => replaceError,
      __elk_reinstantiate: () => {
        failed = true;
        if (fails > 0) {
          fails -= 1;
          replaceError = new RangeError('out of memory');
          throw replaceError;
        }
        instance += 1;
        failed = false;
        replaceError = undefined;
      },
      layout_json: (graph) => {
        if (graph === 'bad') {
          throw new WebAssembly.RuntimeError('unreachable');
        }
        return 'laid out ' + graph;
      },
    };
    const guarded = guardWasmStack(module, true);
    expect(() => guarded.layout_json('bad')).toThrow(WebAssembly.RuntimeError);
    // Not on the instance in which the call failed: the second try fails as well.
    let failure;
    try {
      guarded.layout_json('good');
    } catch (error) {
      failure = error;
    }
    expect(failure.message).toBe('The WASM module could not be replaced after a failed layout.');
    expect(failure.cause).toBeInstanceOf(RangeError);
    expect(guarded._cachedMemory).toEqual({ instance: 1 });
    expect(guarded.layout_json('good')).toBe('laid out good');
    expect(guarded._cachedMemory).toEqual({ instance: 2 });
  });

  it('replaces the instance after an Error that stopped the WASM code', () => {
    // A plain `Error` thrown from JS into the WASM code (`throw_str`): the stack pointer stays down.
    const stackPointer = { value: 1000 };
    let replaced = 0;
    const module = {
      wasm_exports: () => ({ __stack_pointer: stackPointer }),
      __elk_memory: () => ({}),
      __elk_replacing: () => null,
      __elk_failed: () => false,
      __elk_stack_top: () => 1000,
      __elk_reinstantiate: () => {
        replaced += 1;
        stackPointer.value = 1000;
      },
      layout_json: (graph) => {
        if (graph === 'thrown inside') {
          stackPointer.value = 900;
        }
        if (graph === 'other realm') {
          throw vm.runInNewContext('new Error("failed: other realm")');
        }
        throw new Error('failed: ' + graph);
      },
    };
    const guarded = guardWasmStack(module, true);
    expect(() => guarded.layout_json('returned')).toThrow('failed: returned');
    // The `Error` of another realm, as the glue may run in one.
    expect(() => guarded.layout_json('other realm')).toThrow('failed: other realm');
    expect(replaced).toBe(0);
    expect(() => guarded.layout_json('thrown inside')).toThrow('failed: thrown inside');
    expect(replaced).toBe(1);
  });

  it('takes the stack pointer between calls from the glue, also once it has started', () => {
    const stackPointer = { value: 900 };
    let stackTop = null;
    let replaced = 0;
    const module = {
      wasm_exports: () => ({ __stack_pointer: stackPointer }),
      __elk_memory: () => ({}),
      __elk_replacing: () => null,
      __elk_failed: () => false,
      __elk_stack_top: () => stackTop,
      __elk_reinstantiate: () => {
        replaced += 1;
        stackPointer.value = 1000;
      },
      layout_json: (graph) => {
        if (graph === 'inside') {
          stackPointer.value = 900;
        }
        throw new Error('failed: ' + graph);
      },
    };
    // Made before the glue started its first instance.
    const guarded = guardWasmStack(module, true);
    stackTop = 1000;
    stackPointer.value = 1000;
    expect(() => guarded.layout_json('returned')).toThrow('failed: returned');
    expect(replaced).toBe(0);
    expect(() => guarded.layout_json('inside')).toThrow('failed: inside');
    expect(replaced).toBe(1);
  });

  it('takes the stack pointer between calls from the glue', () => {
    // A call that did not go through a guard left the stack pointer down.
    const stackPointer = { value: 900 };
    let replaced = 0;
    const module = {
      wasm_exports: () => ({ __stack_pointer: stackPointer }),
      __elk_memory: () => ({}),
      __elk_replacing: () => null,
      __elk_failed: () => false,
      __elk_stack_top: () => 1000,
      __elk_reinstantiate: () => {
        replaced += 1;
        stackPointer.value = 1000;
      },
      layout_json: (graph) => {
        throw new Error('failed: ' + graph);
      },
    };
    const guarded = guardWasmStack(module, true);
    expect(() => guarded.layout_json('x')).toThrow('failed: x');
    expect(replaced).toBe(1);
    // An error that the Rust code returned keeps the new instance.
    expect(() => guarded.layout_json('y')).toThrow('failed: y');
    expect(replaced).toBe(1);
  });

  it('gives a copy of the backend the memory of the current instance', async () => {
    const expected = await elkWasm.layout(validGraph);
    const copy = new ELKApi({ backend: { ...backend } });
    expect({ ...backend }._cachedMemory).toBeUndefined();
    // Its `wasm_memory` says that it reads the current memory, so that no caller keeps that.
    expect({ ...backend }.wasm_memory.elkCurrentMemory).toBe(true);
    expect(await copy.layout(validGraph)).toEqual(expected);
    expect(() => backend.layout_json(JSON.stringify(hyperedgeGraph), '{}')).toThrow(WebAssembly.RuntimeError);
    expect(await copy.layout(validGraph)).toEqual(expected);
  });

  it('reads the memory of a backend without a guard once', async () => {
    const glue = require('../dist/wasm-node/org_eclipse_elk_wasm.js');
    // A module that a guard did not wrap, from a build without `patch-wasm-glue.js`.
    let reads = 0;
    const plain = {};
    for (const name of Object.keys(glue)) {
      if (typeof glue[name] === 'function' && name.indexOf('__elk_') !== 0) {
        plain[name] = glue[name];
      }
    }
    plain.wasm_memory = () => {
      reads += 1;
      return glue.wasm_memory();
    };
    const elk = new ELKApi({ backend: plain });
    const expected = await elkWasm.layout(validGraph);
    expect(await elk.layout(validGraph)).toEqual(expected);
    expect(await elk.layout(validGraph)).toEqual(expected);
    expect(reads).toBe(1);
  });

  it('lets every object over the Node glue see a new instance', () => {
    const glue = require('../dist/wasm-node/org_eclipse_elk_wasm.js');
    const other = guardWasmStack(glue, true);
    const memory = other._cachedMemory;
    expect(() => backend.layout_json(JSON.stringify(hyperedgeGraph), '{}')).toThrow(WebAssembly.RuntimeError);
    expect(other._cachedMemory).not.toBe(memory);
    expect(other._cachedMemory).toBe(backend._cachedMemory);
    expect(JSON.parse(other.layout_json(JSON.stringify(validGraph), '{}')).children).toHaveLength(2);
  });

  it('replaces the instance of the web glue synchronously or asynchronously', async () => {
    const web = await import('../dist/wasm/org_eclipse_elk_wasm.js');
    web.initSync({ module: fs.readFileSync(path.join(here, '../dist/wasm/org_eclipse_elk_wasm_bg.wasm')) });
    const expected = web.layout_json(JSON.stringify(validGraph), '{}');
    const graphJson = JSON.stringify(hyperedgeGraph);
    // Node: synchronously (`load-wasm.js` falls back to this glue).
    const sync = guardWasmStack(web, true);
    let memory = sync._cachedMemory;
    expect(() => sync.layout_json(graphJson, '{}')).toThrow(WebAssembly.RuntimeError);
    expect(sync.__elk_recovering).toBe(null);
    expect(sync._cachedMemory).not.toBe(memory);
    expect(sync.layout_json(JSON.stringify(validGraph), '{}')).toBe(expected);
    // Browser: asynchronously; the old instance stays until then.
    const browser = guardWasmStack(web);
    memory = browser._cachedMemory;
    expect(() => browser.layout_json(graphJson, '{}')).toThrow(WebAssembly.RuntimeError);
    expect(web.__elk_replacing()).toBeInstanceOf(Promise);
    expect(web.wasm_memory()).toBe(memory);
    const pending = browser.__elk_recovering;
    // An object that cannot wait creates a new instance now. It stays, none waits for the
    // asynchronous one any more, and that one is not started when it ends.
    expect(sync.layout_json(JSON.stringify(validGraph), '{}')).toBe(expected);
    const replaced = web.__elk_memory();
    expect(replaced).not.toBe(memory);
    expect(browser.__elk_recovering).toBe(null);
    expect(await pending).toBe(browser);
    expect(browser._cachedMemory).toBe(replaced);
    expect(sync._cachedMemory).toBe(browser._cachedMemory);
    expect(await whenReady(browser, (ready) => ready.layout_json(JSON.stringify(validGraph), '{}')))
      .toBe(expected);
    // A synchronous replacement that fails leaves the asynchronous one, which then starts. The
    // object that cannot wait says that it could not replace the instance, and why.
    memory = browser._cachedMemory;
    expect(() => browser.layout_json(graphJson, '{}')).toThrow(WebAssembly.RuntimeError);
    const Instance = WebAssembly.Instance;
    WebAssembly.Instance = function() { throw new RangeError('no instance'); };
    let failure;
    try {
      expect(() => web.__elk_reinstantiate(true)).toThrow('no instance');
      try {
        sync.layout_json(JSON.stringify(validGraph), '{}');
      } catch (error) {
        failure = error;
      }
    } finally {
      WebAssembly.Instance = Instance;
    }
    expect(failure.message).toBe('The WASM module could not be replaced after a failed layout.');
    expect(failure.cause).toBeInstanceOf(RangeError);
    expect(browser.__elk_recovering).not.toBe(null);
    // The glue keeps why, for every object over it, until a replacement succeeds.
    expect(web.__elk_failure()).toBeInstanceOf(RangeError);
    expect(await browser.__elk_recovering).toBe(browser);
    expect(web.__elk_failed()).toBe(false);
    expect(web.__elk_failure()).toBe(undefined);
    expect(browser._cachedMemory).not.toBe(memory);
  });

  it('lays out the graph that was passed in the browser FakeWorker after a failed replacement', async () => {
    const fetch = globalThis.fetch;
    const instantiate = WebAssembly.instantiate;
    globalThis.fetch = async (url) => new Response(fs.readFileSync(fileURLToPath(url)),
      { headers: { 'Content-Type': 'application/wasm' } });
    try {
      const { Worker: FakeWorker } = require('../js/elk-worker.browser.js');
      const worker = new FakeWorker();
      const replies = new Map();
      worker.onmessage = (event) => replies.get(event.data.id)(event.data);
      let id = 0;
      const post = (graph) => new Promise((resolve) => {
        replies.set(++id, resolve);
        worker.postMessage({ id, cmd: 'layout', graph });
      });
      // A graph that JSON cannot give, before the module is there.
      const cyclic = { id: 'root', children: [] };
      cyclic.self = cyclic;
      const cyclicReply = post(cyclic);
      // The graph of the moment it is posted, as a Web Worker copies it then.
      const changed = JSON.parse(JSON.stringify(validGraph));
      const changedReply = post(changed);
      changed.children.push({ id: 'c', width: 20, height: 20 });
      expect((await cyclicReply).error.message).toContain('circular');
      expect((await changedReply).data.children).toHaveLength(2);
      // The asynchronous replacement after the trap fails.
      WebAssembly.instantiate = () => Promise.reject(new Error('no instance'));
      expect((await post(hyperedgeGraph)).error.message).toContain('unreachable');
      await new Promise((resolve) => setTimeout(resolve, 0));
      // The next message makes the second try and waits for it; the caller changes its graph
      // meanwhile.
      let begin;
      let release;
      const begun = new Promise((resolve) => { begin = resolve; });
      const gate = new Promise((resolve) => { release = resolve; });
      WebAssembly.instantiate = function(...args) {
        begin();
        return gate.then(() => instantiate.apply(WebAssembly, args));
      };
      const graph = JSON.parse(JSON.stringify(validGraph));
      const reply = post(graph);
      await begun;
      graph.children.push({ id: 'c', width: 20, height: 20 });
      release();
      expect((await reply).data.children).toHaveLength(2);
    } finally {
      globalThis.fetch = fetch;
      WebAssembly.instantiate = instantiate;
    }
  });

  it('refuses glue that it cannot patch fully', () => {
    // The generated glue as wasm-pack wrote it.
    const unpatched = (file) => {
      const text = fs.readFileSync(path.join(here, '../dist', file), 'utf8');
      const patch = text.indexOf('\n// Added by scripts/patch-wasm-glue.js');
      return (patch >= 0 ? text.slice(0, patch) : text).replace('    elkRecordStackTop();\n', '');
    };
    const script = path.join(here, '../scripts/patch-wasm-glue.js');
    const run = (web, node) => {
      const dist = fs.mkdtempSync(path.join(os.tmpdir(), 'elk-glue-'));
      fs.mkdirSync(path.join(dist, 'wasm'));
      fs.mkdirSync(path.join(dist, 'wasm-node'));
      fs.writeFileSync(path.join(dist, 'wasm/org_eclipse_elk_wasm.js'), web);
      fs.writeFileSync(path.join(dist, 'wasm-node/org_eclipse_elk_wasm.js'), node);
      const result = spawnSync(process.execPath, [script, dist], { encoding: 'utf8' });
      const patchedNode = fs.readFileSync(path.join(dist, 'wasm-node/org_eclipse_elk_wasm.js'), 'utf8');
      const patchedWeb = fs.readFileSync(path.join(dist, 'wasm/org_eclipse_elk_wasm.js'), 'utf8');
      fs.rmSync(dist, { recursive: true });
      return { status: result.status, stderr: result.stderr, patchedNode, patchedWeb };
    };
    const web = unpatched('wasm/org_eclipse_elk_wasm.js');
    const node = unpatched('wasm-node/org_eclipse_elk_wasm.js');
    expect(run(web, node).status).toBe(0);
    // A memory-view cache that a new instance does not reset.
    const extraCache = 'let cachedFloat64ArrayMemory0 = null;\n';
    const refused = run(extraCache + web, node);
    expect(refused.status).toBe(1);
    expect(refused.stderr).toContain('cachedFloat64ArrayMemory0 = null; in __wbg_finalize_init');
    // Neither file is written then.
    expect(refused.patchedNode).toBe(node);
    expect(run(web.replace('let wasmModule, wasm;', 'let wasm;'), node).status).toBe(1);
    // Only `__wbg_finalize_init` records the stack pointer, also after a function that ends alike.
    const decoy = 'function elkDecoy() {\n    wasm.__wbindgen_start();\n    return wasm;\n}\n';
    const withDecoy = run(decoy + web, node).patchedWeb;
    expect(withDecoy.startsWith(decoy)).toBe(true);
    expect(withDecoy.split('    elkRecordStackTop();\n')).toHaveLength(2);
    expect(withDecoy).toContain('    wasm.__wbindgen_start();\n    elkRecordStackTop();\n    return wasm;\n}\n');
    const otherEnd = run(web.replace('    wasm.__wbindgen_start();\n    return wasm;\n}\n',
      '    wasm.__wbindgen_start();\n    return instance;\n}\n'), node);
    expect(otherEnd.status).toBe(1);
    expect(otherEnd.stderr).toContain('at the end of __wbg_finalize_init');
    // Without `__wbg_finalize_init`, every file is still checked and nothing else fails.
    const renamed = run(web.split('__wbg_finalize_init').join('__wbg_finalize'),
      node.replace('const ret = wasm.memory;', 'const ret = wasm.memory0;'));
    expect(renamed.status).toBe(1);
    expect(renamed.stderr).toContain('wasm/org_eclipse_elk_wasm.js, missing');
    expect(renamed.stderr).toContain('wasm-node/org_eclipse_elk_wasm.js, missing');
    expect(renamed.stderr).not.toContain('    at ');
    // A missing glue file is reported as well.
    const dist = fs.mkdtempSync(path.join(os.tmpdir(), 'elk-glue-'));
    fs.mkdirSync(path.join(dist, 'wasm'));
    fs.writeFileSync(path.join(dist, 'wasm/org_eclipse_elk_wasm.js'), web);
    const noNode = spawnSync(process.execPath, [script, dist], { encoding: 'utf8' });
    const webAfter = fs.readFileSync(path.join(dist, 'wasm/org_eclipse_elk_wasm.js'), 'utf8');
    fs.rmSync(dist, { recursive: true });
    expect(noNode.status).toBe(1);
    expect(noNode.stderr).toContain('missing wasm-bindgen glue');
    expect(noNode.stderr).not.toContain('    at ');
    expect(webAfter).toBe(web);
    // The nodejs glue resets every cache itself.
    const patched = run(web, extraCache + node);
    expect(patched.status).toBe(0);
    expect(patched.patchedNode).toContain('cachedFloat64ArrayMemory0 = null; cachedUint8ArrayMemory0 = null;');
    // Run again, the script replaces its earlier code.
    const again = run(web, patched.patchedNode);
    expect(again.status).toBe(0);
    expect(again.patchedNode).toBe(patched.patchedNode);
  });

  it('leaves a module without either export unchanged', () => {
    const plain = { layout_json: () => '{}' };
    expect(guardWasmStack(plain)).toBe(plain);
  });

  it('keeps the copies in the worker scripts the same as wasm-stack-guard.js', () => {
    const body = (file) => {
      const text = fs.readFileSync(path.join(here, '../js', file), 'utf8');
      const start = text.indexOf('function guardWasmStack(wasm, synchronous) {');
      const end = text.indexOf('\n}\n', text.indexOf('function whenReady('));
      expect(start).toBeGreaterThanOrEqual(0);
      return text.slice(start, end);
    };
    expect(body('elk-worker.browser.js')).toBe(body('wasm-stack-guard.js'));
    expect(body('elk-worker.js')).toBe(body('wasm-stack-guard.js'));
  });

  it('keeps the rule of the live editor the same as wasm-stack-guard.js', () => {
    // `packages/elk-live` cannot load this CommonJS file, so it has its own copy of the rule.
    const rule = "if (name === 'RuntimeError' || name === 'RangeError' || name === 'InternalError') {";
    const guard = fs.readFileSync(path.join(here, '../js/wasm-stack-guard.js'), 'utf8');
    const editor = fs.readFileSync(path.join(here, '../../../packages/elk-live/src/elk/elk-layout.ts'), 'utf8');
    expect(guard).toContain(rule);
    expect(editor).toContain(rule);
    expect(editor).toContain('pointer.value !== top');
  });
});
