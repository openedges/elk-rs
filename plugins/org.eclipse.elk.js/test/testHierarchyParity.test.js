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

// `outer` contains `da`. `outer -> a` ends on the compound itself, `da -> a` crosses its
// border when `crossing` is set.
function compoundGraph(layoutOptions, crossing) {
  return {
    id: 'root',
    layoutOptions: { 'elk.algorithm': 'elk.layered', ...layoutOptions },
    children: [
      { id: 'outer', children: [{ id: 'da', width: 152, height: 44 }] },
      { id: 'a', width: 152, height: 44 },
    ],
    edges: [
      { id: 'outer-a', sources: ['outer'], targets: ['a'] },
      ...(crossing ? [{ id: 'da-a', sources: ['da'], targets: ['a'] }] : []),
    ],
  };
}

// `n1` in the first layer, `n2` and `n3` in the second one.
function fanOutGraph(layoutOptions) {
  return {
    id: 'root',
    layoutOptions: { 'elk.algorithm': 'elk.layered', 'elk.direction': 'DOWN', ...layoutOptions },
    children: [
      { id: 'n1', width: 152, height: 44 },
      { id: 'n2', width: 152, height: 44 },
      { id: 'n3', width: 152, height: 44 },
    ],
    edges: [
      { id: 'n1-n2', sources: ['n1'], targets: ['n2'] },
      { id: 'n1-n3', sources: ['n1'], targets: ['n3'] },
    ],
  };
}

const clone = (graph) => JSON.parse(JSON.stringify(graph));
const child = (graph, id) => graph.children.find((node) => node.id === id);
const edge = (graph, id) => graph.edges.find((e) => e.id === id);

function route(graph, id) {
  const sections = edge(graph, id).sections;
  expect(sections).toHaveLength(1);
  const { startPoint, bendPoints = [], endPoint } = sections[0];
  return [startPoint, ...bendPoints, endPoint].map((point) => [point.x, point.y]);
}

// Node geometry and edge routes, the part of the result both engines must agree on.
function geometry(node) {
  return {
    id: node.id,
    x: node.x,
    y: node.y,
    width: node.width,
    height: node.height,
    children: (node.children || []).map(geometry),
    edges: (node.edges || []).map((e) => ({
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

function expectGeometryCloseTo(actual, expected) {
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
  walk(geometry(actual), geometry(expected), 'root');
}

function expectRoute(actual, expected) {
  expect(actual).toHaveLength(expected.length);
  expected.forEach(([x, y], index) => {
    expect(actual[index][0]).toBeCloseTo(x, 6);
    expect(actual[index][1]).toBeCloseTo(y, 6);
  });
}

describe('hierarchical layered parity with ELK 0.12.2', () => {

  it('places the port of an edge on a compound beside a border crossing (INCLUDE_CHILDREN)', async () => {
    const graph = compoundGraph({
      'elk.hierarchyHandling': 'INCLUDE_CHILDREN',
      'elk.direction': 'DOWN',
      'spacing.baseValue': 40,
    }, true);
    const reference = await elkjs.layout(clone(graph));

    for (const [name, elk] of backends) {
      const out = await elk.layout(clone(graph));
      expectGeometryCloseTo(out, reference);

      // elkjs 0.12.2 / ELK Java 0.12.2
      expect(out.width, name).toBeCloseTo(203.33333333333334, 6);
      expect(out.height, name).toBeCloseTo(181, 6);
      expect(child(out, 'outer').x, name).toBeCloseTo(15.333333333333343, 6);
      expect(child(out, 'a').y, name).toBeCloseTo(125, 6);
      expectRoute(route(out, 'outer-a'), [[113.33333333333334, 80], [113.33333333333334, 125]]);
      expectRoute(route(out, 'da-a'), [
        [103.33333333333334, 68],
        [103.33333333333334, 105],
        [62.66666666666667, 105],
        [62.66666666666667, 125],
      ]);
    }
  });

  it('keeps that port beside the border crossing in every direction', async () => {
    for (const direction of ['DOWN', 'UP', 'RIGHT', 'LEFT']) {
      const graph = compoundGraph({
        'elk.hierarchyHandling': 'INCLUDE_CHILDREN',
        'elk.direction': direction,
      }, true);
      const reference = await elkjs.layout(clone(graph));

      for (const [, elk] of backends) {
        expectGeometryCloseTo(await elk.layout(clone(graph)), reference);
      }
    }
  });

  it('keeps the port in the middle of its side without a border crossing', async () => {
    const graph = compoundGraph({
      'elk.hierarchyHandling': 'INCLUDE_CHILDREN',
      'elk.direction': 'DOWN',
    }, false);
    const reference = await elkjs.layout(clone(graph));

    for (const [, elk] of backends) {
      const out = await elk.layout(clone(graph));
      expectGeometryCloseTo(out, reference);
      const outer = child(out, 'outer');
      expectRoute(route(out, 'outer-a'), [
        [outer.x + outer.width / 2, outer.y + outer.height],
        [100, 100],
      ]);
    }
  });

  it('leaves an edge that leaves its hierarchy level unrouted (SEPARATE_CHILDREN)', async () => {
    const optionSets = [
      { 'elk.hierarchyHandling': 'SEPARATE_CHILDREN', 'elk.direction': 'DOWN' },
      // SEPARATE_CHILDREN is also what a graph without the option resolves to.
      { 'elk.direction': 'DOWN' },
    ];

    for (const options of optionSets) {
      const graph = compoundGraph(options, true);
      const reference = await elkjs.layout(clone(graph));
      expect(edge(reference, 'da-a').sections).toBeUndefined();

      for (const [name, elk] of backends) {
        const out = await elk.layout(clone(graph));
        expectGeometryCloseTo(out, reference);

        expect(out.width, name).toBeCloseTo(200, 6);
        expect(out.height, name).toBeCloseTo(156, 6);
        expect(child(out, 'a').x, name).toBeCloseTo(24, 6);
        expect(child(out, 'a').y, name).toBeCloseTo(100, 6);
        expectRoute(route(out, 'outer-a'), [[100, 80], [100, 100]]);

        const crossing = edge(out, 'da-a');
        expect(crossing, name).not.toHaveProperty('sections');
        expect(crossing.container, name).toBe('root');
      }
    }
  });

  it('still rejects an edge from a child to its own parent (SEPARATE_CHILDREN)', async () => {
    const graph = {
      id: 'root',
      layoutOptions: {
        'elk.algorithm': 'elk.layered',
        'elk.hierarchyHandling': 'SEPARATE_CHILDREN',
      },
      children: [
        {
          id: 'A',
          children: [{ id: 'a1' }, { id: 'a2' }],
          edges: [{ id: 'a1:0', sources: ['a1'], targets: ['A'] }],
        },
        { id: 'r0' },
      ],
    };

    await expect(elkjs.layout(clone(graph)))
      .rejects.toThrow('org.eclipse.elk.core.UnsupportedGraphException');
    // The WASM build cannot unwind, so it reports every ELK exception as a trap
    // (`RuntimeError: unreachable`) and is left out here.
    for (const [, elk] of backends.filter(([name]) => name !== 'WASM')) {
      await expect(elk.layout(clone(graph)))
        .rejects.toThrow('org.eclipse.elk.core.UnsupportedGraphException');
    }
  });

  it('scales the layered spacings with spacing.baseValue', async () => {
    const optionSets = [
      { 'spacing.baseValue': 40 },
      { 'spacing.baseValue': '40' },
      { 'elk.layered.spacing.baseValue': 40 },
      { 'org.eclipse.elk.layered.spacing.baseValue': 40 },
    ];

    for (const options of optionSets) {
      const graph = fanOutGraph(options);
      const reference = await elkjs.layout(clone(graph));

      for (const [name, elk] of backends) {
        const out = await elk.layout(clone(graph));
        expectGeometryCloseTo(out, reference);

        expect(out.width, name).toBeCloseTo(368, 6);
        expect(out.height, name).toBeCloseTo(152, 6);
        expect(child(out, 'n2').y, name).toBeCloseTo(96, 6);
        expect(child(out, 'n3').x, name).toBeCloseTo(204, 6);
      }
    }
  });

  it('keeps explicitly set spacings and the default base value', async () => {
    const cases = [
      // [layout options, width, height, y of n2, x of n3]
      [{}, 348, 132, 76, 184],
      [{ 'spacing.baseValue': 20 }, 348, 132, 76, 184],
      [{ 'spacing.baseValue': 40, 'elk.spacing.nodeNode': 30 }, 358, 152, 96, 194],
    ];

    for (const [options, width, height, n2y, n3x] of cases) {
      const graph = fanOutGraph(options);
      const reference = await elkjs.layout(clone(graph));

      for (const [name, elk] of backends) {
        const out = await elk.layout(clone(graph));
        expectGeometryCloseTo(out, reference);

        expect(out.width, name).toBeCloseTo(width, 6);
        expect(out.height, name).toBeCloseTo(height, 6);
        expect(child(out, 'n2').y, name).toBeCloseTo(n2y, 6);
        expect(child(out, 'n3').x, name).toBeCloseTo(n3x, 6);
      }
    }
  });

  it('applies spacing.baseValue to the nested graph that sets it', async () => {
    const nested = (rootOptions, outerOptions) => ({
      id: 'root',
      layoutOptions: { 'elk.algorithm': 'elk.layered', 'elk.direction': 'DOWN', ...rootOptions },
      children: [
        {
          id: 'outer',
          layoutOptions: outerOptions,
          children: [
            { id: 'n1', width: 152, height: 44 },
            { id: 'n2', width: 152, height: 44 },
          ],
          edges: [{ id: 'n1-n2', sources: ['n1'], targets: ['n2'] }],
        },
        { id: 'a', width: 152, height: 44 },
      ],
      edges: [{ id: 'outer-a', sources: ['outer'], targets: ['a'] }],
    });
    const cases = [
      // [graph, height of outer, y of n2]
      [
        nested({ 'elk.hierarchyHandling': 'INCLUDE_CHILDREN' }, { 'spacing.baseValue': 60 }),
        172,
        116,
      ],
      [
        nested({}, {
          'elk.algorithm': 'elk.layered',
          'elk.direction': 'DOWN',
          'spacing.baseValue': 60,
        }),
        172,
        116,
      ],
      // The base value of the root does not reach the nested graph.
      [
        nested({ 'elk.hierarchyHandling': 'INCLUDE_CHILDREN', 'spacing.baseValue': 60 }, {}),
        132,
        76,
      ],
    ];

    for (const [graph, outerHeight, n2y] of cases) {
      const reference = await elkjs.layout(clone(graph));

      for (const [name, elk] of backends) {
        const out = await elk.layout(clone(graph));
        expectGeometryCloseTo(out, reference);

        const outer = child(out, 'outer');
        expect(outer.height, name).toBeCloseTo(outerHeight, 6);
        expect(child(outer, 'n2').y, name).toBeCloseTo(n2y, 6);
        expect(child(out, 'a').y, name).toBeCloseTo(204, 6);
      }
    }
  });
});

// A hierarchy of `depth` levels: each node holds a sibling of the next one and the next one, with
// an edge between the two.
function deepHierarchy(depth) {
  const innermost = { id: `n${depth}`, width: 10, height: 10 };
  let node = innermost;
  for (let level = depth - 1; level >= 0; level--) {
    node = {
      id: `n${level}`,
      width: 10,
      height: 10,
      children: [{ id: `s${level}`, width: 10, height: 10 }, node],
      edges: [{ id: `e${level}`, sources: [`s${level}`], targets: [`n${level + 1}`] }],
    };
  }
  return { id: 'root', children: [node] };
}

describe('hierarchy deeper than 63 levels with global layout options', () => {
  // `serde_json` reads 128 levels of nesting by default; with global options the graph is read
  // into JSON values, which failed with `recursion limit exceeded`. elkjs lays it out.
  it('lays out like elkjs on every backend', async () => {
    const options = { layoutOptions: { 'elk.direction': 'DOWN' } };
    const reference = await elkjs.layout(deepHierarchy(100), options);
    for (const [, elk] of backends) {
      expectGeometryCloseTo(await elk.layout(deepHierarchy(100), options), reference);
    }
  });
});
