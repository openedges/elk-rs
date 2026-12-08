/**
 * The live editor replaces the WASM instance after a failed layout, with the patched web glue of
 * `plugins/org.eclipse.elk.js/dist/wasm` (`sh build.sh` there builds it).
 */
import { describe, it, expect } from 'vitest';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { layoutWith } from '../src/elk/elk-layout';

const here = path.dirname(fileURLToPath(import.meta.url));
const dist = path.resolve(here, '../../../plugins/org.eclipse.elk.js/dist/wasm');
const glue = path.join(dist, 'org_eclipse_elk_wasm.js');

const validGraph = JSON.stringify({
  id: 'root',
  children: [
    { id: 'a', width: 20, height: 20 },
    { id: 'b', width: 20, height: 20 },
  ],
  edges: [{ id: 'e', sources: ['a'], targets: ['b'] }],
});

// Fails in the force layout (`Graph must not contain hyperedges.`), a trap in WASM.
const failingGraph = JSON.stringify({
  id: 'root',
  layoutOptions: { 'elk.algorithm': 'force' },
  children: [
    { id: 'a', width: 20, height: 20 },
    { id: 'b', width: 20, height: 20 },
    { id: 'c', width: 20, height: 20 },
  ],
  edges: [{ id: 'e', sources: ['a', 'b'], targets: ['c'] }],
});

describe('layoutWith', () => {
  it('keeps laying out after failed layouts', async () => {
    if (!fs.existsSync(glue)) {
      throw new Error(`${glue} is missing: run "sh build.sh" in plugins/org.eclipse.elk.js first`);
    }
    const web = await import(pathToFileURL(glue).href);
    web.initSync({ module: fs.readFileSync(path.join(dist, 'org_eclipse_elk_wasm_bg.wasm')) });
    const expected = await layoutWith(web, validGraph, '{}');
    // Without a new instance, every layout failed after about 300 of these.
    for (let i = 0; i < 400; i++) {
      await expect(layoutWith(web, failingGraph, '{}')).rejects.toThrow();
    }
    expect(await layoutWith(web, validGraph, '{}')).toBe(expected);
    // An error that the Rust code returns keeps the instance.
    await web.__elk_replacing();
    const memory = web.__elk_memory();
    await expect(layoutWith(web, '{', '{}')).rejects.toThrow();
    expect(web.__elk_replacing()).toBe(null);
    expect(web.__elk_memory()).toBe(memory);
  });

  it('says so when the instance cannot be replaced', async () => {
    let failed = false;
    let attempts = 0;
    const reason = new RangeError('out of memory');
    const mod = {
      layout_json: (graph: string) => {
        if (graph === 'bad') {
          throw new WebAssembly.RuntimeError('unreachable');
        }
        return 'laid out';
      },
      __elk_replacing: () => null,
      __elk_failed: () => failed,
      __elk_failure: () => (failed ? reason : undefined),
      __elk_reinstantiate: () => {
        attempts += 1;
        failed = true;
        return Promise.reject(reason);
      },
    };
    await expect(layoutWith(mod, 'bad', '{}')).rejects.toThrow('unreachable');
    await Promise.resolve();
    const failure = await layoutWith(mod, 'good', '{}').catch((error) => error);
    expect(failure.message).toBe('The WASM module could not be replaced after a failed layout.');
    expect(failure.cause).toBe(reason);
    // The one after the trap, and two more for the next layout.
    expect(attempts).toBe(3);
  });

  it('replaces the instance after an Error that left the stack pointer moved', async () => {
    const pointer = { value: 1000 };
    let replaced = 0;
    const mod = {
      layout_json: (graph: string) => {
        if (graph === 'inside') {
          pointer.value = 900;
        }
        throw new Error('failed');
      },
      wasm_exports: () => ({ __stack_pointer: pointer }),
      __elk_stack_top: () => 1000,
      __elk_replacing: () => null,
      __elk_failed: () => false,
      __elk_reinstantiate: () => {
        replaced += 1;
        pointer.value = 1000;
        return Promise.resolve();
      },
    };
    // Returned by the Rust code: the instance stays.
    await expect(layoutWith(mod, 'returned', '{}')).rejects.toThrow('failed');
    expect(replaced).toBe(0);
    await expect(layoutWith(mod, 'inside', '{}')).rejects.toThrow('failed');
    expect(replaced).toBe(1);
  });
});
