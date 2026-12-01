'use strict';

import { describe, it, expect } from 'vitest';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const ELK = require('../js/index.js');
const ELKApi = require('../js/elk-api.js');
const loadWasm = require('../js/load-wasm.js');
const binaryCodec = require('../js/binary-codec.js');

const elkNapi = new ELK();
const wasmBackend = loadWasm();
const elkWasm = new ELKApi({ backend: wasmBackend });

// JSON-only reference backend (strips binary methods to force layout_json).
const napiRaw = elkNapi.backend;
const jsonOnlyBackend = {
  layout_json: (g, o) => napiRaw.layout_json(g, o),
  known_layout_algorithms: () => napiRaw.known_layout_algorithms(),
  known_layout_options: () => napiRaw.known_layout_options(),
  known_layout_categories: () => napiRaw.known_layout_categories(),
};
const elkJsonRef = new ELKApi({ backend: jsonOnlyBackend });

describe('Binary Protocol & WASM Linear I/O', () => {

  it('matches layout_json exactly across algorithms, ports, labels, hierarchy, unicode, and custom primitive fields', async () => {
    const graphs = [
      {
        id: 'root',
        customFlag: true,
        customTag: 'diagram-1',
        layoutOptions: {
          'elk.algorithm': 'layered',
          'elk.direction': 'RIGHT',
          'elk.hierarchyHandling': 'INCLUDE_CHILDREN',
        },
        children: [
          {
            id: '노드_🚀_1',
            width: 40,
            height: 30,
            metaNum: 42,
            ports: [
              {
                id: 'p1',
                width: 6,
                height: 6,
                layoutOptions: { 'elk.port.side': 'EAST' },
                labels: [{ text: '출력_🚀', width: 14, height: 8 }],
              },
            ],
            labels: [{ id: 'lbl_1', text: 'Node One', width: 20, height: 10 }],
          },
          {
            id: 'compound_2',
            width: 50,
            height: 40,
            children: [
              { id: 'c1', width: 20, height: 20, children: [] },
              { id: 'c2', width: 20, height: 20 },
            ],
            edges: [
              { id: 'ce1', sources: ['c1'], targets: ['c2'] },
            ],
          },
        ],
        edges: [
          {
            id: '간선_1',
            sources: ['p1'],
            targets: ['compound_2'],
            edgeKind: 'signal',
            labels: [{ text: 'E1', width: 12, height: 8 }],
          },
          // Cross-hierarchy edge (container moves to LCA 'root')
          {
            id: 'cross_1',
            sources: ['p1'],
            targets: ['c1'],
          },
        ],
      },
      {
        id: 'root',
        layoutOptions: { 'elk.algorithm': 'stress' },
        children: [
          { id: 'a', width: 20, height: 20 },
          { id: 'b', width: 20, height: 20 },
          { id: 'c', width: 20, height: 20 },
        ],
        edges: [
          { id: 'e1', sources: ['a'], targets: ['b'] },
          { id: 'e2', sources: ['b'], targets: ['c'] },
        ],
      },
      {
        id: 'root',
        layoutOptions: { 'elk.algorithm': 'rectpacking' },
        children: [
          { id: 'r1', width: 30, height: 20 },
          { id: 'r2', width: 40, height: 50 },
          { id: 'r3', width: 15, height: 25 },
        ],
      },
      {
        id: 'root',
        layoutOptions: { 'elk.algorithm': 'mrtree' },
        children: [
          { id: 't0', width: 30, height: 20 },
          { id: 't1', width: 30, height: 20 },
          { id: 't2', width: 30, height: 20 },
        ],
        edges: [
          { id: 'te1', sources: ['t0'], targets: ['t1'] },
          { id: 'te2', sources: ['t0'], targets: ['t2'] },
        ],
      },
      {
        id: 'root',
        layoutOptions: { 'elk.algorithm': 'radial' },
        children: [
          { id: 'r0', width: 20, height: 20 },
          { id: 'r1', width: 20, height: 20 },
          { id: 'r2', width: 20, height: 20 },
        ],
        edges: [
          { id: 're1', sources: ['r0'], targets: ['r1'] },
          { id: 're2', sources: ['r0'], targets: ['r2'] },
        ],
      },
    ];

    expect(binaryCodec.supportsBinary(napiRaw)).toBe(true);
    expect(binaryCodec.supportsBinary(wasmBackend)).toBe(true);

    for (const g of graphs) {
      const [expected, napiOut, wasmOut] = await Promise.all([
        elkJsonRef.layout(g),
        elkNapi.layout(g),
        elkWasm.layout(g),
      ]);
      expect(napiOut).toEqual(expected);
      expect(wasmOut).toEqual(expected);
    }
  });

  it('never mutates input graph or shares mutable nested references', async () => {
    const input = {
      id: 'root',
      layoutOptions: { 'elk.algorithm': 'layered' },
      children: [
        { id: 'n1', width: 30, height: 20 },
        { id: 'n2', width: 30, height: 20 },
      ],
      edges: [
        { id: 'e1', sources: ['n1'], targets: ['n2'] },
      ],
    };
    const snapshot = JSON.stringify(input);

    const outNapi = await elkNapi.layout(input);
    const outWasm = await elkWasm.layout(input);
    expect(JSON.stringify(input)).toBe(snapshot);

    outNapi.children[0].x = -999;
    outNapi.layoutOptions['elk.algorithm'] = 'mutated';
    outNapi.edges[0].sources.push('mutated');
    outWasm.children[0].y = -888;

    expect(JSON.stringify(input)).toBe(snapshot);
  });

  it('transparently falls back to layout_json for special constructs and coordinate overrides', async () => {
    const specialGraphs = [
      // Coordinate-mode override
      {
        id: 'root',
        layoutOptions: { 'org.eclipse.elk.json.shapeCoords': 'ROOT' },
        children: [
          {
            id: 'p',
            children: [{ id: 'c', width: 20, height: 20 }],
          },
        ],
      },
      // Custom nested object field (non-primitive)
      {
        id: 'root',
        metadata: { nested: [1, 2, 3] },
        children: [{ id: 'n1', width: 20, height: 20 }],
      },
      // Primitive edge syntax
      {
        id: 'root',
        children: [
          { id: 'n1', width: 20, height: 20 },
          { id: 'n2', width: 20, height: 20 },
        ],
        edges: [{ id: 'e1', source: 'n1', target: 'n2' }],
      },
      // Integer IDs
      {
        id: 0,
        children: [
          { id: 1, width: 20, height: 20 },
          { id: 2, width: 20, height: 20 },
        ],
        edges: [{ id: 10, sources: [1], targets: [2] }],
      },
      // Inside self-loops
      {
        id: 'root',
        children: [
          {
            id: 'n1',
            width: 40,
            height: 40,
            layoutOptions: { 'org.eclipse.elk.insideSelfLoops.activate': true },
            ports: [
              { id: 'slp1', width: 5, height: 5 },
              { id: 'slp2', width: 5, height: 5 },
            ],
          },
        ],
        edges: [
          {
            id: 'sl1',
            sources: ['slp1'],
            targets: ['slp2'],
            layoutOptions: { 'org.eclipse.elk.insideSelfLoops.yo': true },
          },
        ],
      },
      // Negative zero normalization
      {
        id: 'root',
        children: [{ id: 'n1', x: -0, y: -0, width: 20, height: 20 }],
      },
    ];

    for (const g of specialGraphs) {
      const [expected, napiOut, wasmOut] = await Promise.all([
        elkJsonRef.layout(g),
        elkNapi.layout(g),
        elkWasm.layout(g),
      ]);
      expect(napiOut).toEqual(expected);
      expect(wasmOut).toEqual(expected);
    }
  });

  it('maintains 0-byte steady-state WASM memory growth across repeated layouts', async () => {
    const graph = {
      id: 'root',
      layoutOptions: { 'elk.algorithm': 'layered' },
      children: Array.from({ length: 120 }, (_, i) => ({
        id: `n${i}`,
        width: 40,
        height: 25,
      })),
      edges: Array.from({ length: 240 }, (_, i) => ({
        id: `e${i}`,
        sources: [`n${i % 100}`],
        targets: [`n${(i % 100) + 1 + (i % 19)}`],
      })),
    };
    const graphStr = JSON.stringify(graph);

    // Warm up allocator bins, dlmalloc free-chunk layout, and IO scratch buffers.
    for (let i = 0; i < 15; i++) {
      await elkWasm.layout(graph);
      wasmBackend.layout_json(graphStr, '{}');
    }

    const memBefore = wasmBackend.wasm_memory().buffer.byteLength;
    for (let i = 0; i < 30; i++) {
      const res = await elkWasm.layout(graph);
      expect(res.children.length).toBe(120);
      wasmBackend.layout_json(graphStr, '{}');
    }
    const memAfter = wasmBackend.wasm_memory().buffer.byteLength;
    expect(memAfter).toBe(memBefore);
  });

  it('recovers cleanly on WASM after a layout error without poisoning IO buffers', async () => {
    const invalidAlg = {
      id: 'root',
      layoutOptions: { 'elk.algorithm': 'nonexistent.algorithm.id' },
      children: [{ id: 'n1', width: 20, height: 20 }],
    };
    await expect(elkWasm.layout(invalidAlg)).rejects.toThrow();

    const validGraph = {
      id: 'root',
      children: [
        { id: 'a', width: 20, height: 20 },
        { id: 'b', width: 20, height: 20 },
      ],
      edges: [{ id: 'e1', sources: ['a'], targets: ['b'] }],
    };
    const [expected, wasmBin, wasmJsonStr] = await Promise.all([
      elkJsonRef.layout(validGraph),
      elkWasm.layout(validGraph),
      Promise.resolve(wasmBackend.layout_json(JSON.stringify(validGraph), '{}')),
    ]);
    expect(wasmBin).toEqual(expected);
    expect(JSON.parse(wasmJsonStr)).toEqual(expected);
  });

  it('handles edge-0 fallback without leaking pooled endpoints, own __proto__, re-entrant getters, and truncated responses', async () => {
    // 1. Edge 0 fails in collectOptions AFTER endpoints.push(); subsequent binary call must not see stale endpoints.
    const edge0Fallback = {
      id: 'root',
      children: [
        { id: 'a', width: 20, height: 20 },
        { id: 'b', width: 20, height: 20 },
      ],
      edges: [
        {
          id: 'e0',
          sources: ['a'],
          targets: ['b'],
          layoutOptions: { 'org.eclipse.elk.json.edgeCoords': 'ROOT' },
        },
      ],
    };
    const normalAfter = {
      id: 'root',
      children: [
        { id: 'n1', width: 30, height: 20 },
        { id: 'n2', width: 30, height: 20 },
      ],
      edges: [{ id: 'e1', sources: ['n1'], targets: ['n2'] }],
    };
    expect(await elkNapi.layout(edge0Fallback)).toEqual(await elkJsonRef.layout(edge0Fallback));
    expect(await elkNapi.layout(normalAfter)).toEqual(await elkJsonRef.layout(normalAfter));
    expect(await elkWasm.layout(edge0Fallback)).toEqual(await elkJsonRef.layout(edge0Fallback));
    expect(await elkWasm.layout(normalAfter)).toEqual(await elkJsonRef.layout(normalAfter));

    // 2. Own "__proto__" key falls back to layout_json instead of invoking prototype setter.
    const protoGraph = JSON.parse('{"id":"root","__proto__":null,"children":[{"id":"n1","width":20,"height":20}]}');
    const [protoExpected, protoNapi, protoWasm] = await Promise.all([
      elkJsonRef.layout(protoGraph),
      elkNapi.layout(protoGraph),
      elkWasm.layout(protoGraph),
    ]);
    expect(Object.prototype.hasOwnProperty.call(protoNapi, '__proto__')).toBe(
      Object.prototype.hasOwnProperty.call(protoExpected, '__proto__')
    );
    expect(protoNapi).toEqual(protoExpected);
    expect(protoWasm).toEqual(protoExpected);

    // 3. Re-entrant getter calling elk.layout synchronously during collectGraph safely falls back without pool corruption.
    let innerResult = null;
    const reentrantGraph = {
      id: 'root',
      children: [{ id: 'x', width: 20, height: 20 }],
      get customProp() {
        if (!innerResult) {
          innerResult = elkNapi.layout({ id: 'inner', children: [{ id: 'i1', width: 10, height: 10 }] });
        }
        return 'ok';
      },
    };
    const outerRes = await elkNapi.layout(reentrantGraph);
    const resolvedInner = await innerResult;
    expect(outerRes.id).toBe('root');
    expect(outerRes.children[0].id).toBe('x');
    expect(resolvedInner.id).toBe('inner');

    // 4. Truncated binary response throws instead of reading past response bounds.
    const badBackend = {
      layout_binary: () => Buffer.from(new Uint32Array([1, 0]).buffer), // STATUS_OK but missing node geometry
      layout_json: () => '{}',
    };
    expect(() => binaryCodec.tryLayoutBinary(badBackend, normalAfter)).toThrow(/Truncated binary/);
  });

});
