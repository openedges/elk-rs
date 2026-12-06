'use strict';

import { describe, it, expect } from 'vitest';
import { createRequire } from 'node:module';

const require = createRequire(import.meta.url);
const ELK = require('../js/index.js');
const ELKApi = require('../js/elk-api.js');
const loadWasm = require('../js/load-wasm.js');
const ElkJs = require('elkjs');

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

const elkjs = new ElkJs();

const backends = [
  ['layout_json', elkJsonRef],
  ['NAPI', elkNapi],
  ['WASM', elkWasm],
];
// The WASM build cannot unwind, so it reports every ELK exception as a trap
// (`RuntimeError: unreachable`). It is left out where the layout must fail.
const unwindingBackends = backends.filter(([name]) => name !== 'WASM');

const UNSUPPORTED_GRAPH = 'org.eclipse.elk.core.UnsupportedGraphException';

const node = (id, extra) => ({ id, width: 60, height: 40, ...extra });
const port = (id) => ({ id, width: 5, height: 5 });
const edgeOf = (id, source, target, extra) => ({ id, sources: [source], targets: [target], ...extra });
const layered = (layoutOptions, children, edges) => ({
  id: 'root',
  layoutOptions: { 'elk.algorithm': 'elk.layered', ...layoutOptions },
  children,
  edges,
});

const clone = (graph) => JSON.parse(JSON.stringify(graph));
const child = (graph, id) => graph.children.find((n) => n.id === id);
const edge = (graph, id) => graph.edges.find((e) => e.id === id);

// Node and port geometry and edge routes, the part of the result both engines must agree on.
function geometry(n) {
  return {
    id: n.id,
    x: n.x,
    y: n.y,
    width: n.width,
    height: n.height,
    ports: (n.ports || []).map((p) => ({ id: p.id, x: p.x, y: p.y })),
    children: (n.children || []).map(geometry),
    edges: (n.edges || []).map((e) => ({
      id: e.id,
      container: e.container,
      sections: (e.sections || []).map((section) => ({
        startPoint: section.startPoint,
        bendPoints: section.bendPoints || [],
        endPoint: section.endPoint,
      })),
    })),
  };
}

function expectGeometryCloseTo(actual, expected, name) {
  const walk = (a, e, path) => {
    if (typeof e === 'number') {
      expect(a, path).toBeCloseTo(e, 6);
    } else if (Array.isArray(e)) {
      expect(a, path).toHaveLength(e.length);
      e.forEach((item, index) => walk(a[index], item, `${path}[${index}]`));
    } else if (e && typeof e === 'object') {
      expect(Object.keys(a).sort(), path).toEqual(Object.keys(e).sort());
      Object.keys(e).forEach((key) => walk(a[key], e[key], `${path}.${key}`));
    } else {
      expect(a, path).toEqual(e);
    }
  };
  walk(geometry(actual), geometry(expected), name);
}

function route(graph, id) {
  const sections = edge(graph, id).sections;
  expect(sections).toHaveLength(1);
  const { startPoint, bendPoints = [], endPoint } = sections[0];
  return [startPoint, ...bendPoints, endPoint].map((point) => [point.x, point.y]);
}

function expectRoute(actual, expected) {
  expect(actual).toHaveLength(expected.length);
  expected.forEach(([x, y], index) => {
    expect(actual[index][0]).toBeCloseTo(x, 6);
    expect(actual[index][1]).toBeCloseTo(y, 6);
  });
}

// Lays the graph out with every backend and compares each result with elkjs.
async function expectSameAsElkjs(graph, check) {
  const reference = await elkjs.layout(clone(graph));
  for (const [name, elk] of backends) {
    const out = await elk.layout(clone(graph));
    expectGeometryCloseTo(out, reference, name);
    if (check) {
      check(out, name);
    }
  }
  return reference;
}

describe('an edge from a port to the same port (ELK 0.12.2 parity)', () => {

  it('lays out the self loop beside an unconnected node', async () => {
    // Splitting the graph into its connected components used to block.
    const graph = layered(
      {},
      [node('c', { ports: [port('p3')] }), node('d')],
      [edgeOf('l2', 'p3', 'p3')],
    );

    await expectSameAsElkjs(graph, (out, name) => {
      expect(out.width, name).toBeCloseTo(84, 6);
      expect(out.height, name).toBeCloseTo(139, 6);
      expect(child(out, 'c').y, name).toBeCloseTo(87, 6);
      expect(child(out, 'd').y, name).toBeCloseTo(12, 6);
      expectRoute(route(out, 'l2'), [[42, 82], [42, 72], [42, 72], [42, 82]]);
    });
  });

  it('lays out the self loop on a connected node in every direction', async () => {
    for (const direction of ['RIGHT', 'LEFT', 'DOWN', 'UP']) {
      const graph = layered(
        { 'elk.direction': direction },
        [node('c', { ports: [port('p3')] }), node('d')],
        [edgeOf('l2', 'p3', 'p3'), edgeOf('cd', 'c', 'd')],
      );
      await expectSameAsElkjs(graph);
    }
  });

  it('lays out the self loop with every edge routing', async () => {
    for (const edgeRouting of ['ORTHOGONAL', 'POLYLINE', 'SPLINES']) {
      const graph = layered(
        { 'elk.edgeRouting': edgeRouting },
        [node('c', { ports: [port('p3')] }), node('d')],
        [edgeOf('l2', 'p3', 'p3'), edgeOf('cd', 'c', 'd')],
      );
      await expectSameAsElkjs(graph);
    }
  });

  it('lays out several self loops and a regular edge on one port', async () => {
    const graph = layered(
      {},
      [node('c', { ports: [port('p3')] }), node('d')],
      [edgeOf('l2', 'p3', 'p3'), edgeOf('l3', 'p3', 'p3'), edgeOf('pd', 'p3', 'd')],
    );
    await expectSameAsElkjs(graph);
  });

  it('lays out the self loop in a nested graph (INCLUDE_CHILDREN)', async () => {
    const graph = layered(
      { 'elk.hierarchyHandling': 'INCLUDE_CHILDREN' },
      [
        {
          id: 'outer',
          children: [node('c', { ports: [port('p3')] }), node('d')],
          edges: [edgeOf('l2', 'p3', 'p3')],
        },
        node('e'),
      ],
      [edgeOf('oe', 'outer', 'e')],
    );

    await expectSameAsElkjs(graph, (out, name) => {
      expect(out.width, name).toBeCloseTo(188, 6);
      expect(out.height, name).toBeCloseTo(163, 6);
      expectRoute(route(child(out, 'outer'), 'l2'), [[42, 22], [42, 12], [42, 12], [42, 22]]);
    });
  });

  it('rejects an inside self loop from a port to the same port', async () => {
    // ELK Java fails with a ConcurrentModificationException in LayerConstraintPreprocessor,
    // elkjs with a TypeError. The layout used to block instead of failing.
    for (const hierarchyHandling of ['SEPARATE_CHILDREN', 'INCLUDE_CHILDREN']) {
      const graph = layered(
        { 'elk.hierarchyHandling': hierarchyHandling },
        [
          {
            id: 'outer',
            layoutOptions: { 'elk.insideSelfLoops.activate': true },
            ports: [port('op')],
            children: [node('x')],
          },
          node('e'),
        ],
        [edgeOf('lo', 'op', 'op', { layoutOptions: { 'elk.insideSelfLoops.yo': true } })],
      );

      await expect(elkjs.layout(clone(graph))).rejects.toBeDefined();
      for (const [, elk] of unwindingBackends) {
        await expect(elk.layout(clone(graph))).rejects.toThrow(UNSUPPORTED_GRAPH);
      }
    }
  });
});

describe('edges to a node without layout (ELK 0.12.2 parity)', () => {
  const noLayout = { layoutOptions: { 'elk.noLayout': true } };

  it('rejects the edge in a flat import', async () => {
    const edges = [
      edgeOf('ac', 'a', 'c'),
      edgeOf('ca', 'c', 'a'),
      edgeOf('cc', 'c', 'c'),
      edgeOf('ap', 'a', 'p'),
    ];
    // SEPARATE_CHILDREN is also what a graph without the option resolves to.
    const optionSets = [{}, { 'elk.hierarchyHandling': 'SEPARATE_CHILDREN' }];

    for (const options of optionSets) {
      for (const excluded of edges) {
        const graph = layered(
          options,
          [node('a'), node('b'), node('c', { ...noLayout, ports: [port('p')] })],
          [edgeOf('ab', 'a', 'b'), excluded],
        );

        await expect(elkjs.layout(clone(graph))).rejects.toThrow(UNSUPPORTED_GRAPH);
        for (const [, elk] of unwindingBackends) {
          await expect(elk.layout(clone(graph))).rejects.toThrow(UNSUPPORTED_GRAPH);
        }
      }
    }
  });

  it('skips an edge that is excluded from layout itself', async () => {
    const graph = layered(
      {},
      [node('a'), node('b'), node('c', noLayout)],
      [edgeOf('ab', 'a', 'b'), edgeOf('ac', 'a', 'c', noLayout)],
    );

    await expectSameAsElkjs(graph, (out, name) => {
      expect(child(out, 'c').x, name).toBeCloseTo(0, 6);
      expect(child(out, 'c').y, name).toBeCloseTo(0, 6);
      expectRoute(route(out, 'ab'), [[72, 32], [92, 32]]);
      expect(edge(out, 'ac'), name).not.toHaveProperty('sections');
    });
  });

  it('skips the edge in a hierarchical import (INCLUDE_CHILDREN)', async () => {
    const graph = layered(
      { 'elk.hierarchyHandling': 'INCLUDE_CHILDREN' },
      [node('a'), node('b'), node('c', noLayout)],
      [edgeOf('ab', 'a', 'b'), edgeOf('ac', 'a', 'c')],
    );

    await expectSameAsElkjs(graph, (out, name) => {
      expect(out.width, name).toBeCloseTo(164, 6);
      expect(out.height, name).toBeCloseTo(64, 6);
      expectRoute(route(out, 'ab'), [[72, 32], [92, 32]]);
      expect(edge(out, 'ac'), name).not.toHaveProperty('sections');
      expect(edge(out, 'ac').container, name).toBe('root');
    });
  });
});
