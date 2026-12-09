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
// - JavaScript has no `float`, so elkjs does not round a width to a `float` as Java does (the
//   row width of the connected components, and the graph width after node promotion and with
//   `alignment: CENTER`).
// - The root graph of the root port cases has no size. ELK Java divides by that size when it
//   resizes the root graph and writes `NaN` for the y of the root ports, and elkjs writes `null`.
//   The expected files and the backends have the finite result of the corrected reference
//   (`scripts/java/patches/0002-finite-zero-size-resize.patch`, `UPSTREAM_ISSUES.md`).
// - With `considerModelOrder.strategy`, Java sorts the ports of a node with `Collections.sort`
//   (TimSort) and a comparator that answers "less" for both orders of two ports it cannot tell
//   apart. The sort of elkjs compares such a pair in the other order and keeps the ports where
//   TimSort swaps them. The same holds for the nodes of a layer that the model order node
//   comparator sorts.
// - The comparator of the sources in `CoffmanGrahamLayerer` is not consistent either, so the
//   order of the nodes depends on the heap of `java.util.PriorityQueue`. The queue of elkjs is
//   another heap.
// - Java computes the cuts of `validify.strategy: LOOK_BACK` with `int`, which wraps around at
//   `Integer.MIN_VALUE`. The `int` arithmetic of elkjs does not wrap around.
// - Java's `Double.parseDouble` reads a hexadecimal number, and `Integer.parseInt` reads the
//   digits of other Unicode scripts (an enumeration value given by its ordinal). The parsers
//   of elkjs read neither, so elkjs uses the default value.
const elkjsDiffersFromJava = new Set([
  'component_row_width_float',
  'node_promotion_float_order',
  'alignment_center_float',
  'root_port_edge',
  'root_port_edge_reversed',
  'root_port_edge_down',
  'root_port_edge_include_children',
  'root_ports_without_edges_fixed_side',
  'root_ports_without_edges_fixed_side_include_children',
  'root_ports_without_edges_east_and_north',
  'model_order_parallel_edges',
  'include_children_model_order_merge_edges',
  'model_order_enforced_group_include_children',
  'one_sided_greedy_switch_model_order',
  'sort_by_input_model_in_layer_edge',
  'coffman_graham_in_layer_order',
  'coffman_graham_layer_bound',
  'wrapping_look_back',
  'option_parse_double_hexadecimal',
  'option_parse_enum_unicode_digit',
]);

// ELK Java fails for these cases with an `ArrayIndexOutOfBoundsException`. JavaScript does not
// check the index of an array, so elkjs 0.12.2 goes on with `undefined` and returns a layout.
// The backends follow Java.
const elkjsLaysOutWhereJavaFails = new Set([
  'free_port_both_directions_crossing_counter',
  'include_children_free_port_both_directions',
  'include_children_nested_free_port_both_directions',
  'node_promotion_in_layer_edge_crossing_counter',
]);

// ELK Java runs out of memory for this case. So does elkjs, which ends the Node process, so the
// test does not run elkjs for it.
const elkjsRunsOutOfMemory = new Set([
  'stretch_width_layerer_partition_cycle',
  'min_width_layerer_partition_cycle',
  'interactive_layerer_partition_cycle',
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

// ELK Java fails in `BinaryIndexedTree` with an index outside the tree.
const crossingCounterPortError =
  'org.eclipse.elk.core.UnsupportedGraphException: The crossing counter has no position for the port';

// ELK Java fails with `NoSuchElementException` in the model order node promotion.
const nodePromotionEdgeError =
  'org.eclipse.elk.core.UnsupportedGraphException: The model order node promotion needs an edge that a node does not have.';

// ELK Java fails in `InteractiveExternalPortPositioner`. The error keeps the Java message.
const interactiveExternalPortError =
  'org.eclipse.elk.core.UnsupportedConfigurationException: Interactive layout does not support NORTH/SOUTH ports with incoming _and_ outgoing edges.';

// ELK Java fails with `NullPointerException` for an external port of the root graph (elkjs with
// a `TypeError`).
const rootExternalPortError =
  'org.eclipse.elk.core.UnsupportedGraphException: The root graph has an external port';

// What the backends must report for the graphs that ELK Java does not lay out.
const errorCases = {
  // The JSON importer reports the `JsonImportException` of ELK Java with its message, as elkjs
  // does.
  json_import_edge_without_source:
    "org.eclipse.elk.graph.json.JsonImportException: An edge must have at least one source and one target (edge id: 'h').",
  json_import_primitive_edge_without_source:
    "org.eclipse.elk.graph.json.JsonImportException: Id must be a string or an integer: 'null'.",
  json_import_primitive_edge_port_of_another_node:
    "org.eclipse.elk.graph.json.JsonImportException: The source port of an edge must be a port of the edge's source node (edge id: 'h').",
  json_import_missing_incoming_section:
    "org.eclipse.elk.graph.json.JsonImportException: Referenced edge section does not exist: zz (edge id: 'h').",
  root_port_connected_to_child: rootExternalPortError,
  root_port_connected_to_child_include_children: rootExternalPortError,
  root_port_inside_label: rootExternalPortError,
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
    'org.eclipse.elk.core.UnsupportedGraphException: The source or the target of edge ' +
    'ElkEdge "e" ElkNode "x" (0.0,0.0 | 30.0,30.0) -> ElkNode "y" (0.0,0.0 | 30.0,30.0) could not be found.',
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
  // A port with incoming and outgoing edges on a node with free port sides, where the
  // crossing counter of ELK Java reads a position outside its tree.
  free_port_both_directions_crossing_counter: crossingCounterPortError,
  include_children_free_port_both_directions: crossingCounterPortError,
  include_children_nested_free_port_both_directions: crossingCounterPortError,
  // A hierarchical edge at a compound node with FIXED_RATIO ports and INCLUDE_CHILDREN.
  include_children_fixed_ratio_compound:
    'org.eclipse.elk.core.UnsupportedGraphException: An edge that crosses the border of a node with children is not supported when the node has the port constraints FIXED_RATIO',
  // The model order strategies of node promotion read the first incoming or outgoing edge of a
  // node without one, and the greedy switch counts an in-layer edge that the promotion creates.
  node_promotion_model_order_left_to_right_no_incoming_edge: nodePromotionEdgeError,
  node_promotion_model_order_right_to_left_no_outgoing_edge: nodePromotionEdgeError,
  node_promotion_in_layer_edge_crossing_counter: crossingCounterPortError,
  // The model order layerers: a label dummy node without an incoming edge, and an edge against
  // the model order, where the message names the nodes like Java.
  df_model_order_layerer_label_dummy:
    'org.eclipse.elk.core.UnsupportedGraphException: The DF model order layer assigner found a label dummy node without an incoming edge.',
  bf_model_order_layerer_label_dummy:
    'org.eclipse.elk.core.UnsupportedGraphException: The BF model order layer assigner found a label dummy node without an incoming edge.',
  df_model_order_layerer_edge_against_model_order:
    'org.eclipse.elk.core.UnsupportedGraphException: The DF model order layer assigner placed the edge from n_root.n5 to n_root.n0 in the same or an earlier layer.',
  bf_model_order_layerer_edge_against_model_order:
    'org.eclipse.elk.core.UnsupportedGraphException: The BF model order layer assigner placed the edge from n_root.c to n_root.n5 in the same or an earlier layer.',
  // Partitions whose edges form a cycle: Java runs out of memory, the layout used to block.
  stretch_width_layerer_partition_cycle:
    'org.eclipse.elk.core.UnsupportedGraphException: The stretch width layerer cannot place the remaining nodes because their constraints form a cycle.',
  min_width_layerer_partition_cycle:
    'org.eclipse.elk.core.UnsupportedGraphException: The min width layerer cannot place the remaining nodes because their edges form a cycle.',
  interactive_layerer_partition_cycle:
    'org.eclipse.elk.core.UnsupportedGraphException: The interactive layerer cannot place the nodes because their edges form a cycle.',
  model_order_node_comparator_first_separate_node:
    'org.eclipse.elk.core.UnsupportedGraphException: An edge of a node with the layer constraint FIRST_SEPARATE or LAST_SEPARATE leads to a node that was not placed in a layer.',
  interactive_external_port_north_both_directions: interactiveExternalPortError,
  interactive_external_port_south_both_directions: interactiveExternalPortError,
  // A cycle that the cycle breaker leaves: Java ends with `StackOverflowError`.
  longest_path_layerer_cycle:
    'org.eclipse.elk.core.UnsupportedGraphException: The longest path layerer found a cycle',
  longest_path_source_layerer_cycle:
    'org.eclipse.elk.core.UnsupportedGraphException: The longest path source layerer found a cycle',
  coffman_graham_layerer_cycle:
    'org.eclipse.elk.core.UnsupportedGraphException: The Coffman-Graham layerer found a cycle',
  // The layer constraint processors name the node like Java.
  layer_constraint_last_separate_outgoing_edge:
    "org.eclipse.elk.core.UnsupportedConfigurationException: Node 'root.n0' has its layer constraint set to LAST_SEPARATE",
  layer_constraint_last_outgoing_edge:
    "org.eclipse.elk.core.UnsupportedConfigurationException: Node 'root.n11' has its layer constraint set to LAST",
  median_layer_sweep_include_children:
    'org.eclipse.elk.core.UnsupportedGraphException: The median heuristic found a node without a weight.',
  single_edge_wrapping_long_edge_joiner:
    'org.eclipse.elk.core.UnsupportedGraphException: A long edge dummy node has more incoming than outgoing edges.',
};

const clone = (graph) => JSON.parse(JSON.stringify(graph));

// A coordinate that is not finite is `null` in the JSON output and in the references (which
// cannot tell `NaN` from `Infinity`), and `NaN` or `Infinity` in an elkjs object. All of them
// compare as NaN.
const number = (value) => (value === null || !Number.isFinite(value) ? NaN : value);

// The geometry of a laid-out graph: the position and size of every node, port and label and
// the route and junction points of every edge, keyed by the path of ids to the element.
function collectGeometry(element, elementPath, geometry) {
  for (const key of ['x', 'y', 'width', 'height']) {
    if (typeof element[key] === 'number' || element[key] === null) {
      geometry[`${elementPath}/${key}`] = [number(element[key])];
    }
  }
  if (element.sources) {
    // An edge. One that is not routed has no `sections` member at all.
    if (element.sections) {
      geometry[`${elementPath}/sections`] = [element.sections.length];
      element.sections.forEach((section, index) => {
        const points = [section.startPoint, ...(section.bendPoints || []), section.endPoint];
        geometry[`${elementPath}/section:${index}`] = points.flatMap((point) => [
          number(point.x),
          number(point.y),
        ]);
      });
    }
    if (element.junctionPoints && element.junctionPoints.length > 0) {
      geometry[`${elementPath}/junctionPoints`] = element.junctionPoints.flatMap((point) => [
        number(point.x),
        number(point.y),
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
      if (Number.isNaN(value)) {
        expect(Number.isNaN(actualValues[index]), `${label} ${key}[${index}]`).toBe(true);
      } else {
        expect(actualValues[index], `${label} ${key}[${index}]`).toBeCloseTo(value, 6);
      }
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
    expect(layoutCases).toHaveLength(128);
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
      // elkjs, except where JavaScript does not check an array index. The backends used to
      // return a layout.
      expect(javaResults[name]).toMatch(/^(java\.lang|java\.util|org\.eclipse\.elk\.(core|graph\.json))\./);
      const input = readFixture(`${name}.input.json`);

      if (elkjsRunsOutOfMemory.has(name)) {
        expect(javaResults[name]).toMatch(/^java\.lang\.OutOfMemoryError/);
      } else if (elkjsLaysOutWhereJavaFails.has(name)) {
        expect(javaResults[name]).toMatch(/^java\.lang\.ArrayIndexOutOfBoundsException/);
        await expect(elkjs.layout(clone(input))).resolves.toBeDefined();
      } else {
        await expect(elkjs.layout(clone(input))).rejects.toBeDefined();
      }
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
