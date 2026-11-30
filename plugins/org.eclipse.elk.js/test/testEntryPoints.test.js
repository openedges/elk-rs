/*******************************************************************************
 * Ported from elkjs — Copyright (c) 2021 Kiel University and others.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Eclipse Public License 2.0, https://www.eclipse.org/legal/epl-2.0.
 * This Source Code may also be made available under the following Secondary
 * Licenses when the conditions for such availability set forth in the Eclipse
 * Public License v. 2.0 are satisfied: GPL-3.0, https://www.gnu.org/licenses/gpl-3.0-standalone.html.
 * SPDX-License-Identifier: EPL-2.0 OR GPL-3.0-or-later
 *******************************************************************************/
import { describe, it, expect } from 'vitest';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { spawnSync } from 'node:child_process';
import vm from 'node:vm';

const require = createRequire(import.meta.url);
const __dirname = path.dirname(fileURLToPath(import.meta.url));

const graph = {
  id: "root",
  properties: { 'algorithm': 'layered' },
  children: [
    { id: "n1", width: 30, height: 30 },
    { id: "n2", width: 30, height: 30 },
    { id: "n3", width: 30, height: 30 }
  ],
  edges: [
    { id: "e1", sources: [ "n1" ], targets: [ "n2" ] },
    { id: "e2", sources: [ "n1" ], targets: [ "n3" ] }
  ]
};

describe('Entry point', () => {

  describe('main entry point (direct mode)', () => {
    const ELK = require('../js/index.js');
    const elk = new ELK();

    it('should succeed.', async () => {
      await elk.layout(graph);
    });
  });

  describe('elk-api with fake worker', () => {
    const ELK = require('../js/elk-api.js');
    const elk = new ELK({
      workerFactory: function (_) {
        const { Worker } = require('../js/elk-worker.js');
        return new Worker();
      }
    });

    it('should succeed.', async () => {
      await elk.layout(graph);
    });
  });

  describe('in worker_threads', () => {
    const ELK = require('../js/index.js');
    const elk = new ELK({
      workerUrl: path.join(__dirname, '../js/elk-worker.js')
    });

    it('should succeed.', async () => {
      await elk.layout(graph);
      elk.terminateWorker();
    });
  });

  describe('platform package mapping', () => {
    // Test that platformTriple() returns the correct triple
    // by reading the source and checking the mapping table
    const indexSrc = readFileSync(
      path.join(__dirname, '../js/index.js'), 'utf8'
    );
    const workerSrc = readFileSync(
      path.join(__dirname, '../js/elk-worker.js'), 'utf8'
    );

    it('should define triples for all supported platforms', () => {
      const triples = [
        'darwin-arm64',
        'darwin-x64',
        'linux-x64-gnu',
        'linux-x64-musl',
        'linux-arm64-gnu',
        'win32-x64-msvc',
      ];
      for (const triple of triples) {
        expect(indexSrc).toContain("'" + triple + "'");
        expect(workerSrc).toContain("'" + triple + "'");
      }
    });

    it('should export structured browser/CJS/ESM entrypoints and typings in package.json', () => {
      const pkg = require('../package.json');
      const pkgRoot = path.join(__dirname, '..');

      expect(pkg.types).toBe('typings/elk-api.d.ts');
      expect(pkg.exports['.']).toEqual({
        browser: {
          require: {
            types: './typings/elk-api.d.cts',
            default: './js/index.browser.js',
          },
          types: './typings/elk-api.d.mts',
          default: './js/index.browser.js',
        },
        require: {
          types: './typings/elk-api.d.cts',
          default: './js/index.js',
        },
        types: './typings/elk-api.d.mts',
        default: './js/index.js',
      });
      expect(pkg.exports['./js/elk-worker.js']).toEqual({
        browser: {
          require: {
            types: './typings/elk-worker.d.cts',
            default: './js/elk-worker.browser.js',
          },
          types: './typings/elk-worker.d.mts',
          default: './js/elk-worker.browser.js',
        },
        require: {
          types: './typings/elk-worker.d.cts',
          default: './js/elk-worker.js',
        },
        types: './typings/elk-worker.d.cts',
        default: './js/elk-worker.js',
      });
      expect(pkg.typesVersions['*']['js/elk-worker.js']).toEqual(['typings/elk-worker.d.ts']);

      // Verify every referenced export and typing file exists on disk
      const expectedFiles = [
        'js/index.js',
        'js/index.browser.js',
        'js/elk-worker.js',
        'js/elk-worker.browser.js',
        'typings/elk-api.d.ts',
        'typings/elk-api.d.mts',
        'typings/elk-api.d.cts',
        'typings/elk-worker.d.ts',
        'typings/elk-worker.d.mts',
        'typings/elk-worker.d.cts',
      ];
      for (const rel of expectedFiles) {
        expect(existsSync(path.join(pkgRoot, rel)), `missing ${rel}`).toBe(true);
      }

      const workerMod = require('../js/elk-worker.js');
      expect(workerMod.__esModule).toBe(true);
      expect(workerMod.default).toBe(workerMod.Worker);

      const browserWorkerMod = require('../js/elk-worker.browser.js');
      expect(browserWorkerMod.__esModule).toBe(true);
      expect(browserWorkerMod.default).toBe(browserWorkerMod.Worker);

      const indexMod = require('../js/index.js');
      expect(indexMod.default).toBe(indexMod);
      expect(indexSrc).not.toContain('Object.defineProperty(module.exports, "__esModule"');

      const browserIndexSrc = readFileSync(path.join(__dirname, '../js/index.browser.js'), 'utf8');
      expect(browserIndexSrc).not.toContain('Object.defineProperty(module.exports, "__esModule"');
    });

    it('should keep elk-worker.browser.js free of Node globals and builtins', () => {
      const browserWorkerSrc = readFileSync(
        path.join(__dirname, '../js/elk-worker.browser.js'), 'utf8'
      );
      expect(() => new vm.Script(browserWorkerSrc)).not.toThrow();
      const codeWithoutComments = browserWorkerSrc
        .replace(/\/\*[\s\S]*?\*\//g, '')
        .replace(/\/\/[^\n]*/g, '');
      expect(codeWithoutComments).not.toMatch(/\brequire\s*\(/);
      expect(codeWithoutComments).not.toMatch(/\bprocess\b/);
      expect(codeWithoutComments).not.toMatch(/\bBuffer\b/);
    });

    it('should detect glibc vs musl safely across edge cases in index.js and elk-worker.js', () => {
      const extractProbe = (src) => {
        const start = src.indexOf('var _isMuslCached');
        const end = src.indexOf('function load');
        const fnSrc = src.slice(start, end);
        return (mockProcess) => {
          const ctx = vm.createContext({ process: mockProcess });
          vm.runInContext(
            fnSrc + '\nthis.__probe = { isMusl: isMusl, platformTriple: platformTriple };',
            ctx
          );
          return ctx.__probe;
        };
      };

      const indexProbe = extractProbe(indexSrc);
      const workerProbe = extractProbe(workerSrc);

      for (const makeProbe of [indexProbe, workerProbe]) {
        // glibc linux-x64 -> gnu, memoized to 1 getReport call
        let reportCalls = 0;
        const pGlibc = makeProbe({
          platform: 'linux',
          arch: 'x64',
          report: { getReport: () => { reportCalls++; return { header: { glibcVersionRuntime: '2.35' } }; } },
        });
        expect(pGlibc.platformTriple()).toBe('linux-x64-gnu');
        expect(pGlibc.platformTriple()).toBe('linux-x64-gnu');
        expect(reportCalls).toBe(1);

        // musl variants: absent, empty string, null glibcVersionRuntime
        for (const header of [{}, { glibcVersionRuntime: '' }, { glibcVersionRuntime: null }]) {
          const pMusl = makeProbe({
            platform: 'linux',
            arch: 'x64',
            report: { getReport: () => ({ header }) },
          });
          expect(pMusl.platformTriple()).toBe('linux-x64-musl');
        }

        // throwing / missing report / missing header -> safe fallback to gnu
        for (const mockProc of [
          { platform: 'linux', arch: 'x64', report: { getReport: () => { throw new Error('denied'); } } },
          { platform: 'linux', arch: 'x64', report: null },
          { platform: 'linux', arch: 'x64', report: { getReport: () => null } },
          { platform: 'linux', arch: 'x64', report: { getReport: () => ({}) } },
        ]) {
          expect(makeProbe(mockProc).platformTriple()).toBe('linux-x64-gnu');
        }

        // non-linux-x64 & unknown platforms never call getReport
        for (const [platform, arch, expected] of [
          ['darwin', 'arm64', 'darwin-arm64'],
          ['darwin', 'x64', 'darwin-x64'],
          ['linux', 'arm64', 'linux-arm64-gnu'],
          ['win32', 'x64', 'win32-x64-msvc'],
          ['freebsd', 'x64', null],
        ]) {
          let called = false;
          const pOther = makeProbe({
            platform,
            arch,
            report: { getReport: () => { called = true; return { header: {} }; } },
          });
          expect(pOther.platformTriple()).toBe(expected);
          expect(called).toBe(false);
        }
      }

      // elk-worker.js must not throw ReferenceError when process is undefined
      const pNoProcess = workerProbe(undefined);
      expect(pNoProcess.platformTriple()).toBeNull();
      expect(pNoProcess.isMusl()).toBe(false);
    });

    it('should try platform package before local .node and WASM', () => {
      // Verify the loading order in source: @openedges/elk-layout-* package -> platform .node -> generic .node -> WASM
      const pkgIdx = indexSrc.indexOf("'@openedges/elk-layout-'");
      const platformLocalIdx = indexSrc.indexOf("'../dist/elk-layout.'");
      const genericLocalIdx = indexSrc.indexOf("'../dist/elk-layout.node'");
      const wasmIdx = indexSrc.indexOf("./load-wasm.js");
      expect(pkgIdx).toBeLessThan(platformLocalIdx);
      expect(platformLocalIdx).toBeLessThan(genericLocalIdx);
      expect(genericLocalIdx).toBeLessThan(wasmIdx);
    });
  });

  describe('WASM fallback works when no NAPI binary', () => {
    it('initializes the release WASM in direct, fake-worker, and worker_threads modes', () => {
      // Copy only JS and WASM outside the repo so no optional native package or
      // local .node file can satisfy the loader accidentally.
      const isolated = mkdtempSync(path.join(tmpdir(), 'elk-layout-wasm-fallback-'));
      try {
        cpSync(path.join(__dirname, '../js'), path.join(isolated, 'js'), { recursive: true });
        cpSync(path.join(__dirname, '../dist/wasm'), path.join(isolated, 'dist/wasm'), { recursive: true });
        if (existsSync(path.join(__dirname, '../dist/wasm-node'))) {
          cpSync(path.join(__dirname, '../dist/wasm-node'), path.join(isolated, 'dist/wasm-node'), { recursive: true });
        }
        const script = `
          const assert = require('node:assert/strict');
          const ELK = require('./js/index.js');
          const API = require('./js/elk-api.js');
          const FakeWorker = require('./js/elk-worker.js').Worker;
          const path = require('node:path');
          const graph = ${JSON.stringify(graph)};
          (async () => {
            for (const elk of [new ELK(), new API({ workerFactory: () => new FakeWorker() }),
              new ELK({ workerUrl: path.resolve('./js/elk-worker.js') })]) {
              try {
                const output = await elk.layout(graph);
                assert.equal(output.children.length, 3);
                assert(output.children.every(node => Number.isFinite(node.x) && Number.isFinite(node.y)));
              } finally { elk.terminateWorker(); }
            }
          })().catch(error => { console.error(error); process.exitCode = 1; });
        `;
        const result = spawnSync(process.execPath, ['-e', script], {
          cwd: isolated, encoding: 'utf8', timeout: 20000,
        });
        expect(result.error, result.stderr).toBeUndefined();
        expect(result.status, result.stderr).toBe(0);
      } finally {
        rmSync(isolated, { recursive: true, force: true });
      }
    }, 30000);
  });

  describe('browser worker lazy retry and API edge cases', () => {
    const loadWasm = require('../js/load-wasm.js');

    it('should lazily initialize and retry WASM on transient errors in Web Worker mode without unhandled rejections', async () => {
      const realWasm = loadWasm();
      const workerFiles = ['../js/elk-worker.browser.js', '../js/elk-worker.js'];

      for (const relPath of workerFiles) {
        const rawSrc = readFileSync(path.join(__dirname, relPath), 'utf8');
        const instrumented = rawSrc.replace(
          /import\(['"]\.\.\/dist\/wasm\/org_eclipse_elk_wasm\.js['"]\)/g,
          '__mockImport()'
        );

        let importCalls = 0;
        let initCalls = 0;
        let strCalls = 0;
        let bytesCalls = 0;
        const posted = [];
        const unhandled = [];
        const onUnhandled = (err) => unhandled.push(err);
        process.on('unhandledRejection', onUnhandled);

        try {
          const mockModule = {
            default: () => {
              initCalls++;
              if (initCalls === 1) {
                return Promise.reject(new Error('transient wasm init failure'));
              }
              return Promise.resolve();
            },
            layout_json: (g, o) => {
              strCalls++;
              return realWasm.layout_json(g, o);
            },
            layout_json_bytes: (g, o) => {
              bytesCalls++;
              return realWasm.layout_json_bytes(g, o);
            },
            known_layout_algorithms: () => realWasm.known_layout_algorithms(),
            known_layout_options: () => realWasm.known_layout_options(),
            known_layout_categories: () => realWasm.known_layout_categories(),
          };

          const selfObj = {
            postMessage: (msg) => posted.push(msg),
            onmessage: null,
          };

          const ctx = vm.createContext({
            self: selfObj,
            TextEncoder,
            setTimeout,
            Promise,
            Error,
            Object,
            String,
            JSON,
            __mockImport: () => {
              importCalls++;
              if (importCalls === 1) {
                return Promise.reject(new Error('transient network failure'));
              }
              return Promise.resolve(mockModule);
            },
          });

          vm.runInContext(instrumented, ctx);
          await new Promise((r) => setTimeout(r, 10));

          // Lazy: no eager import before first message, zero unhandled rejections
          expect(importCalls).toBe(0);
          expect(unhandled).toEqual([]);
          expect(typeof selfObj.onmessage).toBe('function');

          // 1st message triggers import failure -> error message, resets promise
          selfObj.onmessage({ data: { id: 1, cmd: 'algorithms' } });
          await new Promise((r) => setTimeout(r, 10));
          expect(importCalls).toBe(1);
          expect(posted[0]).toEqual({ id: 1, error: { message: 'transient network failure' } });

          // 2nd message retries import, hits transient wasm.default() failure -> resets promise
          selfObj.onmessage({ data: { id: 2, cmd: 'algorithms' } });
          await new Promise((r) => setTimeout(r, 10));
          expect(importCalls).toBe(2);
          expect(initCalls).toBe(1);
          expect(posted[1]).toEqual({ id: 2, error: { message: 'transient wasm init failure' } });

          // 3rd & 4th concurrent messages retry, deduplicate import/init, and both succeed (<256B uses layout_json)
          selfObj.onmessage({ data: { id: 3, cmd: 'register', algorithms: ['layered'] } });
          selfObj.onmessage({ data: { id: 4, cmd: 'layout', graph: { id: 'root', children: [{ id: 'n1', width: 10, height: 10 }] } } });
          await new Promise((r) => setTimeout(r, 20));
          expect(importCalls).toBe(3);
          expect(initCalls).toBe(2);
          expect(strCalls).toBe(1);
          expect(bytesCalls).toBe(0);
          const msg3 = posted.find((m) => m.id === 3);
          const msg4 = posted.find((m) => m.id === 4);
          expect(msg3).toEqual({ id: 3, data: null });
          expect(msg4.error).toBeUndefined();
          expect(msg4.data.children.length).toBe(1);

          // Cached fast path + >=256B UTF-8 layout_json_bytes dispatch
          const bigGraph = {
            id: 'root',
            layoutOptions: { 'elk.algorithm': 'layered' },
            children: Array.from({ length: 10 }, (_, i) => ({
              id: `노드_${i}`,
              width: 30,
              height: 30,
            })),
            edges: Array.from({ length: 9 }, (_, i) => ({
              id: `간선_${i}`,
              sources: [`노드_${i}`],
              targets: [`노드_${i + 1}`],
            })),
          };
          selfObj.onmessage({ data: { id: 5, cmd: 'layout', graph: bigGraph } });
          expect(importCalls).toBe(3);
          expect(bytesCalls).toBe(1);
          const msg5 = posted.find((m) => m.id === 5);
          expect(msg5.error).toBeUndefined();
          expect(msg5.data.children.length).toBe(10);
          expect(unhandled).toEqual([]);
        } finally {
          process.off('unhandledRejection', onUnhandled);
        }
      }
    });

    it('should support browser main-thread FakeWorker in elk-worker.browser.js without Node globals', async () => {
      const realWasm = loadWasm();
      const rawSrc = readFileSync(path.join(__dirname, '../js/elk-worker.browser.js'), 'utf8');
      const instrumented = rawSrc.replace(
        /import\(['"]\.\.\/dist\/wasm\/org_eclipse_elk_wasm\.js['"]\)/g,
        '__mockImport()'
      );
      const mockModuleObj = { exports: {} };
      const ctx = vm.createContext({
        window: {},
        self: {},
        module: mockModuleObj,
        exports: mockModuleObj.exports,
        TextEncoder,
        setTimeout,
        Promise,
        Error,
        Object,
        String,
        JSON,
        __mockImport: () => Promise.resolve({
          default: () => Promise.resolve(),
          layout_json: (g, o) => realWasm.layout_json(g, o),
          layout_json_bytes: (g, o) => realWasm.layout_json_bytes(g, o),
          known_layout_algorithms: () => realWasm.known_layout_algorithms(),
          known_layout_options: () => realWasm.known_layout_options(),
          known_layout_categories: () => realWasm.known_layout_categories(),
        }),
      });
      vm.runInContext(instrumented, ctx);

      expect(mockModuleObj.exports.__esModule).toBe(true);
      expect(mockModuleObj.exports.default).toBe(mockModuleObj.exports.Worker);

      const ELKApi = require('../js/elk-api.js');
      const elk = new ELKApi({
        workerFactory: () => new mockModuleObj.exports.Worker(),
      });
      const res = await elk.layout(graph);
      expect(res.children.length).toBe(3);
      elk.terminateWorker();
    });

    it('should handle layout(graph, null) without throwing synchronously in direct and worker modes', async () => {
      const ELK = require('../js/index.js');
      const ELKApi = require('../js/elk-api.js');
      const { Worker } = require('../js/elk-worker.js');

      const elkDirect = new ELK({
        defaultLayoutOptions: { 'elk.direction': 'DOWN' },
      });
      const directPromise = elkDirect.layout(graph, null);
      expect(directPromise).toBeInstanceOf(Promise);
      const directResult = await directPromise;
      expect(directResult.children.length).toBe(3);

      const missingGraphPromise = elkDirect.layout(null, null);
      expect(missingGraphPromise).toBeInstanceOf(Promise);
      await expect(missingGraphPromise).rejects.toThrow(/Missing mandatory parameter 'graph'/);

      const elkWorker = new ELKApi({ workerFactory: () => new Worker() });
      const workerPromise = elkWorker.layout(graph, null);
      expect(workerPromise).toBeInstanceOf(Promise);
      const workerResult = await workerPromise;
      expect(workerResult.children.length).toBe(3);
      elkWorker.terminateWorker();
    });

    it('should handle layoutOptions with custom toJSON() returning undefined or an object', async () => {
      const ELK = require('../js/index.js');
      const ELKApi = require('../js/elk-api.js');
      const { Worker } = require('../js/elk-worker.js');
      const wasmBackend = loadWasm();

      const elkNapi = new ELK();
      const elkWasm = new ELK({ backend: wasmBackend });
      const elkWorker = new ELKApi({ workerFactory: () => new Worker() });

      const bigGraph = {
        id: 'root',
        layoutOptions: { 'elk.algorithm': 'layered' },
        children: Array.from({ length: 10 }, (_, i) => ({
          id: `n${i}`,
          width: 30,
          height: 30,
        })),
        edges: Array.from({ length: 9 }, (_, i) => ({
          id: `e${i}`,
          sources: [`n${i}`],
          targets: [`n${i + 1}`],
        })),
      };

      // toJSON() returning undefined must normalize to '{}' across NAPI, WASM bytes path, and Worker
      const undefOpts = { a: 1, toJSON() { return undefined; } };
      const [resNapi, resWasm, resWorker] = await Promise.all([
        elkNapi.layout(bigGraph, { layoutOptions: undefOpts }),
        elkWasm.layout(bigGraph, { layoutOptions: undefOpts }),
        elkWorker.layout(bigGraph, { layoutOptions: undefOpts }),
      ]);
      expect(resWasm).toEqual(resNapi);
      expect(resWorker).toEqual(resNapi);

      // Prototype toJSON() returning layout options object must be honored
      const proto = {
        toJSON() {
          return { 'org.eclipse.elk.layered.spacing.nodeNodeBetweenLayers': '47' };
        },
      };
      const protoOpts = Object.create(proto);
      const twoNode = {
        id: 'root',
        layoutOptions: { 'elk.direction': 'RIGHT' },
        children: [
          { id: 'a', width: 10, height: 10 },
          { id: 'b', width: 10, height: 10 },
        ],
        edges: [{ id: 'e', sources: ['a'], targets: ['b'] }],
      };
      const resProto = await elkNapi.layout(twoNode, { layoutOptions: protoOpts });
      expect(Math.abs(resProto.children[0].x - resProto.children[1].x)).toBe(10 + 47);

      elkWorker.terminateWorker();
    });

    it('should clean up resolver and reject cleanly when worker.postMessage throws synchronously', async () => {
      const ELKApi = require('../js/elk-api.js');
      const fakeSyncThrowWorker = {
        onmessage: null,
        postMessage(msg) {
          if (msg.cmd === 'register') {
            setTimeout(() => {
              if (this.onmessage) {
                this.onmessage({ data: { id: msg.id, data: null } });
              }
            }, 0);
            return;
          }
          throw new Error('DataCloneError: simulated sync postMessage failure');
        },
        terminate() {},
      };

      const elk = new ELKApi({ workerFactory: () => fakeSyncThrowWorker });
      // Allow register response to flush
      await new Promise((r) => setTimeout(r, 10));
      expect(Object.keys(elk.worker.resolvers)).toEqual([]);

      const layoutPromise = elk.layout(graph);
      expect(layoutPromise).toBeInstanceOf(Promise);
      await expect(layoutPromise).rejects.toThrow(/DataCloneError/);
      expect(Object.keys(elk.worker.resolvers)).toEqual([]);
      elk.terminateWorker();
    });
  });

});
