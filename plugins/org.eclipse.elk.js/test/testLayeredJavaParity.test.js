'use strict';

import { describe, it, expect } from 'vitest';
import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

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

// The cases of `tests/layered_java_parity`: graphs outside the model corpus that the layered
// algorithm used to lay out differently from ELK Java 0.12.2. `<name>.expected.json` is the
// output of unmodified ELK Java 0.12.2; `references.json` has the Java result of every case.
const fixtureDirectory = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  '../../../tests/layered_java_parity',
);
const readFixture = (fileName) =>
  JSON.parse(fs.readFileSync(path.join(fixtureDirectory, fileName), 'utf8'));
const javaResults = readFixture('references.json').results;
const layoutCases = Object.keys(javaResults).filter((name) => javaResults[name] === 'layout');

// elkjs 0.12.2 differs from ELK Java 0.12.2 for these cases, and the backends follow Java:
// - JavaScript has no `float`, so elkjs does not round the row width of the connected
//   components to a `float` as Java does.
// - elkjs leaves a coordinate of a root port that the input does not set as `null`.
// - With `considerModelOrder.strategy`, Java sorts the ports of a node with `Collections.sort`
//   (TimSort) and a comparator that answers "less" for both orders of two ports it cannot tell
//   apart. The sort of elkjs compares such a pair in the other order and keeps the ports where
//   TimSort swaps them.
const elkjsDiffersFromJava = new Set([
  'component_row_width_float',
  'root_port_edge',
  'root_port_edge_reversed',
  'root_port_edge_down',
  'root_port_edge_include_children',
  'model_order_parallel_edges',
  'include_children_model_order_merge_edges',
]);

// A hierarchical port with a fixed side across the layout direction: ELK Java fails in the
// greedy switch crossing counter (two edges, POLYLINE) or in the spline router (SPLINES).
const greedySwitchPortError =
  'org.eclipse.elk.core.UnsupportedGraphException: The greedy switch crossing counter has no position for the port';
const splinePortError =
  'org.eclipse.elk.core.UnsupportedGraphException: The spline edge router has no y coordinate for a port';

// ELK Java fails in `SelfLoopType.fromPortSides`. The error keeps the Java message.
const undefinedPortSideError =
  'org.eclipse.elk.core.UnsupportedConfigurationException: Port sides must not contain UNDEFINED';

// ELK Java fails in `ElkGraphUtil.getSourceNode`. The error keeps the Java message.
const notSimpleEdgeError =
  "org.eclipse.elk.core.UnsupportedConfigurationException: Passed edge is not 'simple'.";

// What the backends must report for the graphs that ELK Java does not lay out.
const errorCases = {
  post_compaction_port_self_loop:
    'org.eclipse.elk.core.UnsupportedConfigurationException: Invalid hitboxes for scanline constraint calculation.',
  network_simplex_flexible_node_port_self_loop:
    'org.eclipse.elk.core.UnsupportedConfigurationException: NEdge must have a source and target NNode specified.',
  inside_self_loop_two_ports_across_direction:
    'org.eclipse.elk.core.UnsupportedGraphException: A graph has a layer without nodes',
  network_simplex_flexible_node_port_position:
    'org.eclipse.elk.core.UnsupportedGraphException: The network simplex node placement has no position for a port',
  hierarchical_port_across_direction_polyline: greedySwitchPortError,
  hierarchical_port_across_direction_polyline_down: greedySwitchPortError,
  hierarchical_port_across_direction_splines: splinePortError,
  hierarchical_port_across_direction_splines_down: splinePortError,
  // An edge between two children of a compound node that is excluded from layout.
  include_children_no_layout_compound_edge:
    'org.eclipse.elk.core.UnsupportedGraphException: The source of edge e could not be found',
  // A self loop between two ports without a side on a node with fixed port sides.
  self_loop_ports_without_side_fixed_side: undefinedPortSideError,
  self_loop_ports_without_side_fixed_side_right: undefinedPortSideError,
  // The dummy node of a hierarchical port that is not in a layer of its graph.
  hierarchical_port_dummy_without_layer:
    'org.eclipse.elk.core.UnsupportedGraphException: A node that is not in a layer of its graph is reached',
  // An edge with two sources or two targets. The flat import keeps the Java message.
  hyperedge_two_sources: notSimpleEdgeError,
  hyperedge_two_targets: notSimpleEdgeError,
  include_children_hyperedge_two_sources:
    'org.eclipse.elk.core.UnsupportedGraphException: Hyperedges are not supported.',
};

const clone = (graph) => JSON.parse(JSON.stringify(graph));

// The geometry of a laid-out graph: the position and size of every node, port and label and
// the route and junction points of every edge, keyed by the path of ids to the element.
function collectGeometry(element, elementPath, geometry) {
  for (const key of ['x', 'y', 'width', 'height']) {
    if (typeof element[key] === 'number') {
      geometry[`${elementPath}/${key}`] = [element[key]];
    }
  }
  if (element.sources) {
    // An edge. One that is not routed has no `sections` member at all.
    if (element.sections) {
      geometry[`${elementPath}/sections`] = [element.sections.length];
      element.sections.forEach((section, index) => {
        const points = [section.startPoint, ...(section.bendPoints || []), section.endPoint];
        geometry[`${elementPath}/section:${index}`] = points.flatMap((point) => [point.x, point.y]);
      });
    }
    if (element.junctionPoints && element.junctionPoints.length > 0) {
      geometry[`${elementPath}/junctionPoints`] = element.junctionPoints.flatMap((point) => [
        point.x,
        point.y,
      ]);
    }
  }
  for (const list of ['children', 'ports', 'labels', 'edges']) {
    (element[list] || []).forEach((child, index) => {
      const id = child.id === undefined ? index : child.id;
      collectGeometry(child, `${elementPath}/${list}:${id}`, geometry);
    });
  }
  return geometry;
}

function expectSameGeometry(actual, expected, label) {
  const actualGeometry = collectGeometry(actual, '', {});
  const expectedGeometry = collectGeometry(expected, '', {});
  expect(Object.keys(actualGeometry).sort(), label).toEqual(Object.keys(expectedGeometry).sort());
  for (const [key, expectedValues] of Object.entries(expectedGeometry)) {
    const actualValues = actualGeometry[key];
    expect(actualValues, `${label} ${key}`).toHaveLength(expectedValues.length);
    expectedValues.forEach((value, index) => {
      expect(actualValues[index], `${label} ${key}[${index}]`).toBeCloseTo(value, 6);
    });
  }
}

describe('layered Java reference cases (ELK 0.12.2 parity)', () => {

  it('has a case for every fixture', () => {
    const inputs = fs
      .readdirSync(fixtureDirectory)
      .filter((fileName) => fileName.endsWith('.input.json'))
      .map((fileName) => fileName.replace('.input.json', ''))
      .sort();
    expect(inputs).toEqual(Object.keys(javaResults).sort());
    expect(layoutCases).toHaveLength(63);
    expect(Object.keys(errorCases).sort()).toEqual(
      Object.keys(javaResults).filter((name) => javaResults[name] !== 'layout').sort(),
    );
  });

  for (const name of layoutCases) {
    it(`lays out ${name} like ELK Java`, async () => {
      const input = readFixture(`${name}.input.json`);
      const expected = readFixture(`${name}.expected.json`);

      for (const [backendName, elk] of backends) {
        const out = await elk.layout(clone(input));
        expectSameGeometry(out, expected, `${name} (${backendName})`);
      }

      if (!elkjsDiffersFromJava.has(name)) {
        const reference = await elkjs.layout(clone(input));
        expectSameGeometry(reference, expected, `${name} (elkjs)`);
      }
    });
  }

  for (const [name, message] of Object.entries(errorCases)) {
    it(`rejects ${name} like ELK Java`, async () => {
      // ELK Java fails for the graph with the exception in `references.json`, and so does
      // elkjs. The backends used to return a layout.
      expect(javaResults[name]).toMatch(/^(java\.lang|org\.eclipse\.elk\.core)\./);
      const input = readFixture(`${name}.input.json`);

      await expect(elkjs.layout(clone(input))).rejects.toBeDefined();
      for (const [, elk] of unwindingBackends) {
        await expect(elk.layout(clone(input))).rejects.toThrow(message);
      }
    });
  }

  it('keeps the WASM backend usable after a graph that ELK Java does not lay out', async () => {
    // The WASM build reports the error as a trap. The same instance must lay out the next
    // graph as before.
    const input = readFixture('network_simplex_port_self_loop.input.json');
    const expected = readFixture('network_simplex_port_self_loop.expected.json');
    for (const name of Object.keys(errorCases)) {
      await expect(elkWasm.layout(readFixture(`${name}.input.json`))).rejects.toBeDefined();
      const out = await elkWasm.layout(clone(input));
      expectSameGeometry(out, expected, `after ${name} (WASM)`);
    }
  });

  it('moves the source port of an edge between two root ports with the root border', async () => {
    // The edge makes `rp` an output of the root graph. `rq` keeps its position.
    const input = readFixture('root_port_edge.input.json');
    for (const [backendName, elk] of backends) {
      const out = await elk.layout(clone(input));
      const port = (id) => out.ports.find((p) => p.id === id);
      expect(out.width, backendName).toBeCloseTo(84, 6);
      expect(port('rp').x, backendName).toBeCloseTo(84, 6);
      expect(port('rq').x, backendName).toBeCloseTo(0, 6);
      expect(out.edges[0], backendName).not.toHaveProperty('sections');
    }
  });
});
