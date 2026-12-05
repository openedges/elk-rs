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

describe('ELK 0.12.5 parity regressions (#1-#4 & elk.* binary fallback)', () => {

  it('routes standalone insideSelfLoops.yo with orthogonal bendPoints and falls back cleanly for elk.* aliases (#1)', async () => {
    for (const yoKey of ['insideSelfLoops.yo', 'elk.insideSelfLoops.yo']) {
      const graph = {
        id: 'g',
        layoutOptions: { algorithm: 'layered' },
        children: [{ id: 'a', width: 140, height: 32 }],
        edges: [{
          id: 'e',
          sources: ['a'],
          targets: ['a'],
          layoutOptions: { [yoKey]: 'true' },
        }],
      };

      expect(binaryCodec.tryLayoutBinary(napiRaw, graph)).toBeUndefined();

      const [expected, napiOut, wasmOut] = await Promise.all([
        elkJsonRef.layout(graph),
        elkNapi.layout(graph),
        elkWasm.layout(graph),
      ]);
      expect(napiOut).toEqual(expected);
      expect(wasmOut).toEqual(expected);

      expect(napiOut.width).toBeCloseTo(164, 6);
      expect(napiOut.height).toBeCloseTo(66, 6);
      expect(napiOut.children[0].x).toBeCloseTo(12, 6);
      expect(napiOut.children[0].y).toBeCloseTo(22, 6);
      const sec = napiOut.edges[0].sections[0];
      expect(sec.startPoint.y).toBeCloseTo(22, 6);
      expect(sec.endPoint.y).toBeCloseTo(22, 6);
      expect(sec.bendPoints).toHaveLength(2);
      expect(sec.bendPoints[0].x).toBeCloseTo(12 + 140 / 3, 6);
      expect(sec.bendPoints[0].y).toBeCloseTo(12, 6);
      expect(sec.bendPoints[1].x).toBeCloseTo(12 + 280 / 3, 6);
      expect(sec.bendPoints[1].y).toBeCloseTo(12, 6);
    }

    // elk.* pre-layout fallback guards on nodes and coordinate overrides
    const elkFallbackGraphs = [
      {
        id: 'g',
        children: [{
          id: 'a',
          width: 40,
          height: 40,
          layoutOptions: { 'elk.insideSelfLoops.activate': true },
          ports: [{ id: 'p1', width: 5, height: 5 }, { id: 'p2', width: 5, height: 5 }],
        }],
      },
      {
        id: 'g',
        children: [{
          id: 'a',
          width: 40,
          height: 40,
          layoutOptions: {
            'elk.portConstraints': 'FIXED_ORDER',
            'elk.nodeSize.constraints': 'PORTS PORT_LABELS',
          },
          ports: [{
            id: 'p1',
            width: 5,
            height: 5,
            layoutOptions: { 'elk.port.side': 'WEST' },
            labels: [{ text: 'L1', width: 20, height: 10 }],
          }],
        }],
      },
      {
        id: 'g',
        layoutOptions: { 'elk.json.shapeCoords': 'ROOT' },
        children: [{ id: 'p', children: [{ id: 'c', width: 20, height: 20 }] }],
      },
      {
        id: 'g',
        layoutOptions: { 'elk.json.edgeCoords': 'ROOT' },
        children: [{
          id: 'p',
          children: [{ id: 'a', width: 20, height: 20 }, { id: 'b', width: 20, height: 20 }],
          edges: [{ id: 'e', sources: ['a'], targets: ['b'] }],
        }],
      },
    ];

    for (const g of elkFallbackGraphs) {
      expect(binaryCodec.tryLayoutBinary(napiRaw, g)).toBeUndefined();
      const [expected, napiOut, wasmOut] = await Promise.all([
        elkJsonRef.layout(g),
        elkNapi.layout(g),
        elkWasm.layout(g),
      ]);
      expect(napiOut).toEqual(expected);
      expect(wasmOut).toEqual(expected);
    }
  });

  it('matches Java for LongEdgeJoiner alternating unzipping and NetworkSimplexPlacer flexibility (#2)', async () => {
    const unzippingGraph = {
      id: 'g',
      layoutOptions: { 'layered.layerUnzipping.strategy': 'ALTERNATING' },
      children: [
        { id: 'a' },
        {
          id: 'b',
          width: 90,
          layoutOptions: { portConstraints: 'FIXED_POS' },
          ports: [{ id: 'p0' }, { id: 'p3', x: -20 }],
        },
      ],
      edges: [
        { id: 'e0', sources: ['p3'], targets: ['a'] },
        { id: 'e1', sources: ['p3'], targets: ['a'] },
      ],
    };

    expect(binaryCodec.tryLayoutBinary(napiRaw, unzippingGraph)).toBeDefined();
    const [uExpected, uNapi, uWasm] = await Promise.all([
      elkJsonRef.layout(unzippingGraph),
      elkNapi.layout(unzippingGraph),
      elkWasm.layout(unzippingGraph),
    ]);
    expect(uNapi).toEqual(uExpected);
    expect(uWasm).toEqual(uExpected);
    expect(uNapi.width).toBeCloseTo(184, 6);
    expect(uNapi.height).toBeCloseTo(45, 6);
    expect(uNapi.children[0].x).toBeCloseTo(172, 6);
    expect(uNapi.children[0].y).toBeCloseTo(12, 6);
    for (const edge of uNapi.edges) {
      expect(edge.sections[0].startPoint.x).toBeCloseTo(22, 6);
      expect(edge.sections[0].startPoint.y).toBeCloseTo(22, 6);
      expect(edge.sections[0].endPoint.x).toBeCloseTo(172, 6);
      expect(edge.sections[0].endPoint.y).toBeCloseTo(12, 6);
    }

    const nsGraph = {
      id: 'g',
      layoutOptions: {
        algorithm: 'layered',
        'layered.nodePlacement.strategy': 'NETWORK_SIMPLEX',
        'spacing.portsSurrounding': '[top=8,left=8,bottom=8,right=8]',
      },
      children: [{
        id: 'a',
        width: 30,
        height: 30,
        layoutOptions: {
          'layered.nodePlacement.networkSimplex.nodeFlexibility': 'PORT_POSITION',
        },
        ports: [
          { id: 'p', width: 20, height: 20 },
          { id: 'q', width: 20, height: 30 },
          { id: 'r', width: 20, height: 20 },
        ],
      }],
    };

    expect(binaryCodec.tryLayoutBinary(napiRaw, nsGraph)).toBeDefined();
    const [nsExpected, nsNapi, nsWasm] = await Promise.all([
      elkJsonRef.layout(nsGraph),
      elkNapi.layout(nsGraph),
      elkWasm.layout(nsGraph),
    ]);
    expect(nsNapi).toEqual(nsExpected);
    expect(nsWasm).toEqual(nsExpected);
    expect(nsNapi.children[0].ports[0].y).toBeCloseTo(78, 6);
    expect(nsNapi.children[0].ports[1].y).toBeCloseTo(38, 6);
    expect(nsNapi.children[0].ports[2].y).toBeCloseTo(8, 6);

    const interactiveGraph = {
      id: 'g',
      layoutOptions: {
        algorithm: 'layered',
        'layered.crossingMinimization.strategy': 'INTERACTIVE',
        'layered.nodePlacement.strategy': 'NETWORK_SIMPLEX',
        'layered.nodePlacement.networkSimplex.nodeFlexibility.default': 'NODE_SIZE',
      },
      children: [
        { id: 'a', x: 90, y: 90, width: 40, height: 10 },
        { id: 'b', x: 40, y: 90, width: 10, height: 90 },
      ],
      edges: [
        { id: 'e0', sources: ['b'], targets: ['a'] },
        { id: 'e1', sources: ['a'], targets: ['a'] },
      ],
    };

    expect(binaryCodec.tryLayoutBinary(napiRaw, interactiveGraph)).toBeDefined();
    const [iExpected, iNapi, iWasm] = await Promise.all([
      elkJsonRef.layout(interactiveGraph),
      elkNapi.layout(interactiveGraph),
      elkWasm.layout(interactiveGraph),
    ]);
    expect(iNapi).toEqual(iExpected);
    expect(iWasm).toEqual(iExpected);
    expect(iNapi.width).toBeCloseTo(94, 6);
    expect(iNapi.height).toBeCloseTo(114, 6);
    expect(iNapi.children[0].x).toBeCloseTo(42, 6);
    expect(iNapi.children[0].y).toBeCloseTo(47, 6);
  });

  it('matches Java for Box GROUP_MIXED, whitespace-trimmed Double options, f32 rounding, and Fixed junctionPoints (#3)', async () => {
    const boxMixed = {
      id: 'g',
      layoutOptions: {
        algorithm: 'box',
        'box.packingMode': 'GROUP_MIXED',
      },
      children: [
        { id: 'a', width: 30, height: 30 },
        { id: 'b', width: 30, height: 30 },
        { id: 'c', width: 20, height: 120 },
        { id: 'd', width: 10, height: 30 },
      ],
    };
    expect(binaryCodec.tryLayoutBinary(napiRaw, boxMixed)).toBeDefined();
    const [bmExpected, bmNapi, bmWasm] = await Promise.all([
      elkJsonRef.layout(boxMixed),
      elkNapi.layout(boxMixed),
      elkWasm.layout(boxMixed),
    ]);
    expect(bmNapi).toEqual(bmExpected);
    expect(bmWasm).toEqual(bmExpected);
    expect(bmNapi.width).toBe(95);
    expect(bmNapi.height).toBe(150);
    expect(bmNapi.children.map(({ x, y }) => [x, y])).toEqual([
      [50, 15],
      [50, 105],
      [15, 15],
      [50, 60],
    ]);

    const trimmedDouble = {
      id: 'g',
      layoutOptions: {
        algorithm: 'box',
        'spacing.nodeNode': ' 50',
      },
      children: [
        { id: 'a', width: 10, height: 10 },
        { id: 'b', width: 10, height: 10 },
      ],
    };
    expect(binaryCodec.tryLayoutBinary(napiRaw, trimmedDouble)).toBeDefined();
    const [tdExpected, tdNapi, tdWasm] = await Promise.all([
      elkJsonRef.layout(trimmedDouble),
      elkNapi.layout(trimmedDouble),
      elkWasm.layout(trimmedDouble),
    ]);
    expect(tdNapi).toEqual(tdExpected);
    expect(tdWasm).toEqual(tdExpected);
    expect(tdNapi.width).toBe(40);
    expect(tdNapi.height).toBe(100);
    expect(tdNapi.children[1].y).toBe(75);

    const boxF32 = {
      id: 'g',
      layoutOptions: {
        algorithm: 'box',
        'spacing.nodeNode': '33.3',
      },
      children: [
        { id: 'a', width: 20, height: 10 },
        { id: 'b', width: 15, height: 10 },
      ],
    };
    expect(binaryCodec.tryLayoutBinary(napiRaw, boxF32)).toBeDefined();
    const [bfExpected, bfNapi, bfWasm] = await Promise.all([
      elkJsonRef.layout(boxF32),
      elkNapi.layout(boxF32),
      elkWasm.layout(boxF32),
    ]);
    expect(bfNapi).toEqual(bfExpected);
    expect(bfWasm).toEqual(bfExpected);
    expect(bfNapi.height).toBe(83.29999923706055);
    expect(bfNapi.children[0].y).toBe(58.29999923706055);

    const fixedJunctions = {
      id: 'g',
      layoutOptions: {
        algorithm: 'fixed',
        edgeRouting: 'ORTHOGONAL',
      },
      children: [{
        id: 'a',
        x: 10,
        y: 10,
        width: 15,
        height: 10,
        layoutOptions: { position: '(10,10)' },
        ports: [
          { id: 'p', x: 10, y: 10, width: 15, height: 10, layoutOptions: { position: '(10,10)' } },
          { id: 'q', x: 10, y: 10, width: 10, height: 10, layoutOptions: { position: '(10,10)' } },
        ],
      }],
      edges: [
        {
          id: 'e0',
          sources: ['q'],
          targets: ['p'],
          sections: [{
            id: 's0',
            startPoint: { x: 10, y: -15 },
            bendPoints: [{ x: 10, y: 10 }, { x: -15, y: 10 }],
            endPoint: { x: 10, y: -15 },
          }],
        },
        {
          id: 'e1',
          sources: ['p'],
          targets: ['a'],
          sections: [{
            id: 's1',
            startPoint: { x: -15, y: 10 },
            bendPoints: [{ x: -15, y: 10 }],
            endPoint: { x: 10, y: -15 },
          }],
        },
      ],
    };
    const [fjExpected, fjNapi, fjWasm] = await Promise.all([
      elkJsonRef.layout(fixedJunctions),
      elkNapi.layout(fixedJunctions),
      elkWasm.layout(fixedJunctions),
    ]);
    expect(fjNapi).toEqual(fjExpected);
    expect(fjWasm).toEqual(fjExpected);
    expect(fjNapi.width).toBe(65);
    expect(fjNapi.height).toBe(60);
    expect(fjNapi.edges[0].junctionPoints).toEqual([{ x: -15, y: 10 }]);
    expect(fjNapi.edges[1].junctionPoints).toBeUndefined();
  });

  it('populates opposite incomingSections from outgoingSections across NAPI, WASM, and JSON reference (#4)', async () => {
    const graph = {
      id: 'g',
      layoutOptions: { algorithm: 'box' },
      children: [{ id: 'a', width: 10, height: 10 }],
      edges: [{
        id: 'e',
        sources: ['a'],
        targets: ['a'],
        sections: [
          {
            id: 's',
            startPoint: { x: 1, y: 2 },
            endPoint: { x: 3, y: 4 },
            outgoingSections: ['t'],
          },
          {
            id: 't',
            startPoint: { x: 3, y: 4 },
            endPoint: { x: 5, y: 6 },
          },
        ],
      }],
    };

    expect(binaryCodec.tryLayoutBinary(napiRaw, graph)).toBeUndefined();
    const [expected, napiOut, wasmOut] = await Promise.all([
      elkJsonRef.layout(graph),
      elkNapi.layout(graph),
      elkWasm.layout(graph),
    ]);
    expect(napiOut).toEqual(expected);
    expect(wasmOut).toEqual(expected);

    const secs = napiOut.edges[0].sections;
    expect(secs).toHaveLength(2);
    expect(secs[0].id).toBe('s');
    expect(secs[0].outgoingSections).toEqual(['t']);
    expect(secs[0].incomingSections).toBeUndefined();
    expect(secs[1].id).toBe('t');
    expect(secs[1].incomingSections).toEqual(['s']);
    expect(secs[1].outgoingSections).toBeUndefined();
  });

});
