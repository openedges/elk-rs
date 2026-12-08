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
const elkWasm = new ELKApi({ backend: loadWasm() });
const elkjs = new ElkJs();

const backends = [
  ['NAPI', elkNapi],
  ['WASM', elkWasm],
];
// The WASM build cannot unwind, so it reports every ELK exception as a trap
// (`RuntimeError: unreachable`). It is left out where the layout must fail.
const unwindingBackends = backends.filter(([name]) => name !== 'WASM');

// The cases of `tests/algorithms_java_parity`: graphs outside the model corpus that the
// algorithms other than layered used to lay out differently from ELK Java 0.12.2.
// `<name>.expected.json` is the output of unmodified ELK Java 0.12.2; `references.json` has the
// Java result of every case.
const fixtureDirectory = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  '../../../tests/algorithms_java_parity',
);
const readFixture = (fileName) =>
  JSON.parse(fs.readFileSync(path.join(fixtureDirectory, fileName), 'utf8'));
const javaResults = readFixture('references.json').results;
const layoutCases = Object.keys(javaResults).filter((name) => javaResults[name] === 'layout');

// elkjs 0.12.2 has no `topdownpacking` and no `vertiflex`.
const notInElkjs = new Set([
  'topdownpacking_three_nodes',
  'topdownpacking_zero_size_categories',
  'vertiflex_fork',
  'vertiflex_model_order_read_on_node',
]);

// elkjs 0.12.2 differs from ELK Java 0.12.2 for these cases, and the backends follow Java:
// - `disco` computes the bounds of its grid with `int`, which wraps around in Java and not in
//   elkjs.
// - `sporeOverlap` keeps the edges of its overlap graph in a `java.util.HashSet`, whose
//   iteration order elkjs does not have.
// - The `EDGE_LENGTH` optimization of `radial` keeps the first of several rotations with the
//   same edge length, and the last bit of `Math.cos`/`Math.sin` decides between them. The JVM
//   on AArch64 computes them with its own stub (`java_trig`), elkjs with the fdlibm of V8.
// - Java's `KVector.parse` splits a position at the ASCII white space of a Java regular
//   expression; `\s` of JavaScript also matches a no-break space.
const elkjsDiffersFromJava = new Set([
  'disco_single_node',
  'sporeoverlap_overlap_edge_order',
  'radial_edge_length_rotation_tie',
  'fixed_position_no_break_space',
]);

// What the backends must report for the graphs that ELK Java does not lay out.
const errorCases = {
  // Java ends with `NegativeArraySizeException`.
  disco_negative_aspect_ratio:
    'org.eclipse.elk.core.UnsupportedGraphException: The grid of a component has a negative height.',
  // Java ends with `IndexOutOfBoundsException` in `ElkUtil.determineJunctionPoints`.
  fixed_junction_point_no_section:
    'org.eclipse.elk.core.UnsupportedGraphException: The junction points of an edge cannot be determined when another edge at the same port has no edge section.',
  fixed_hyperedge:
    "org.eclipse.elk.core.UnsupportedConfigurationException: Passed edge is not 'simple'.",
  force_hyperedge:
    'org.eclipse.elk.core.UnsupportedGraphException: Graph must not contain hyperedges.',
  force_port_without_side:
    'org.eclipse.elk.core.UnsupportedConfigurationException: Label and node size calculator can only be used with ports that have port sides assigned.',
  // Java ends with `StringIndexOutOfBoundsException` in `FanProcessor`.
  mrtree_fan_identifier_lengths:
    'org.eclipse.elk.core.UnsupportedGraphException: Nodes with more than one parent give the nodes of a level identifiers of different lengths',
  // Java ends with `StackOverflowError` in `NodePlacer.secondWalk`.
  mrtree_sibling_cycle:
    'org.eclipse.elk.core.UnsupportedGraphException: Nodes with more than one parent make the siblings of a level form a cycle',
  // Java ends with `StackOverflowError`.
  radial_cycle:
    'org.eclipse.elk.core.UnsupportedGraphException: The edges that can be reached from the root node form a cycle',
  random_two_sections:
    'org.eclipse.elk.core.UnsupportedGraphException: The random layout cannot route an edge that has more than one edge section.',
  topdown_missing_node_type:
    'org.eclipse.elk.core.UnsupportedConfigurationException: root has not been assigned a top-down node type.',
};

const clone = (graph) => JSON.parse(JSON.stringify(graph));

// The position and size of every node, port and label and the route of every edge, keyed by
// the path of ids to the element.
function collectGeometry(element, elementPath, geometry) {
  for (const key of ['x', 'y', 'width', 'height']) {
    if (typeof element[key] === 'number') {
      geometry[`${elementPath}/${key}`] = [element[key]];
    }
  }
  if (element.sources && element.sections) {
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

describe('Java reference cases of the other algorithms (ELK 0.12.2 parity)', () => {
  it('has a case for every fixture', () => {
    const inputs = fs
      .readdirSync(fixtureDirectory)
      .filter((fileName) => fileName.endsWith('.input.json'))
      .map((fileName) => fileName.replace('.input.json', ''))
      .sort();
    expect(inputs).toEqual(Object.keys(javaResults).sort());
    expect(layoutCases).toHaveLength(36);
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

      if (!notInElkjs.has(name) && !elkjsDiffersFromJava.has(name)) {
        const reference = await elkjs.layout(clone(input));
        expectSameGeometry(reference, expected, `${name} (elkjs)`);
      }
    });
  }

  for (const [name, message] of Object.entries(errorCases)) {
    it(`rejects ${name} like ELK Java`, async () => {
      expect(javaResults[name]).toMatch(
        /^(java\.lang|org\.eclipse\.elk\.core|org\.eclipse\.emf\.common\.util)\./,
      );
      const input = readFixture(`${name}.input.json`);
      await expect(elkjs.layout(clone(input))).rejects.toBeDefined();
      for (const [, elk] of unwindingBackends) {
        await expect(elk.layout(clone(input))).rejects.toThrow(message);
      }
      await expect(elkWasm.layout(clone(input))).rejects.toBeDefined();
    });
  }
});
