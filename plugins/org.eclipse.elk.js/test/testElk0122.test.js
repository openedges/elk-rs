import { describe, expect, it } from 'vitest';
import ELK from '../js/index.js';

describe('ELK 0.12.2 parity regressions', () => {
  it('exposes layerId and positionId layout options', async () => {
    const elk = new ELK();
    const options = await elk.knownLayoutOptions();
    const byId = Object.fromEntries(options.map(option => [option.id, option]));
    expect(byId['org.eclipse.elk.alg.layered.layering.layerId']).toBeDefined();
    expect(byId['org.eclipse.elk.alg.layered.crossingMinimization.positionId']).toBeDefined();
  });

  it('preserves FIXED_ORDER west/east port order with inside self-loops (ELK #1230)', async () => {
    const elk = new ELK();
    for (const hierarchyHandling of ['INCLUDE_CHILDREN', 'SEPARATE_CHILDREN']) {
      const result = await elk.layout({
        id: 'root',
        layoutOptions: {
          'elk.algorithm': 'layered',
          'elk.hierarchyHandling': hierarchyHandling,
        },
        children: [
          {
            id: 'closure',
            width: 100,
            height: 100,
            layoutOptions: {
              'elk.algorithm': 'layered',
              'elk.portConstraints': 'FIXED_ORDER',
              'elk.insideSelfLoops.activate': 'true',
            },
            ports: [
              { id: 'w3', width: 4, height: 4, layoutOptions: { 'elk.port.side': 'WEST', 'elk.port.index': '0' } },
              { id: 'w2', width: 4, height: 4, layoutOptions: { 'elk.port.side': 'WEST', 'elk.port.index': '1' } },
              { id: 'w1', width: 4, height: 4, layoutOptions: { 'elk.port.side': 'WEST', 'elk.port.index': '2' } },
              { id: 'e1', width: 4, height: 4, layoutOptions: { 'elk.port.side': 'EAST', 'elk.port.index': '3' } },
              { id: 'e2', width: 4, height: 4, layoutOptions: { 'elk.port.side': 'EAST', 'elk.port.index': '4' } },
              { id: 'e3', width: 4, height: 4, layoutOptions: { 'elk.port.side': 'EAST', 'elk.port.index': '5' } },
            ],
            edges: [
              {
                id: 'self',
                sources: ['w1'],
                targets: ['e3'],
                layoutOptions: { 'elk.insideSelfLoops.yo': 'true' },
              },
            ],
          },
        ],
      });
      const byId = Object.fromEntries(result.children[0].ports.map(p => [p.id, p]));
      expect(byId.w1.y).toBeLessThan(byId.w2.y);
      expect(byId.w2.y).toBeLessThan(byId.w3.y);
      expect(byId.e1.y).toBeLessThan(byId.e2.y);
      expect(byId.e2.y).toBeLessThan(byId.e3.y);
    }
  });

  it('translates inside self-loop edge labels when root padding changes (ELK #1232)', async () => {
    const elk = new ELK();
    const run = padding => elk.layout({
      id: 'root',
      layoutOptions: {
        'elk.algorithm': 'layered',
        'elk.padding': `[top=${padding},left=${padding},bottom=${padding},right=${padding}]`,
      },
      children: [
        {
          id: 'n',
          width: 0,
          height: 0,
          layoutOptions: { 'elk.insideSelfLoops.activate': 'true' },
          ports: [{ id: 'p1', width: 0, height: 0 }, { id: 'p2', width: 0, height: 0 }],
          edges: [
            {
              id: 'loop',
              sources: ['p1'],
              targets: ['p2'],
              layoutOptions: { 'elk.insideSelfLoops.yo': 'true' },
              labels: [{ text: '1', width: 7, height: 12 }],
            },
          ],
        },
      ],
    });

    const base = await run(12);
    const moved = await run(60);
    const baseNode = base.children[0];
    const movedNode = moved.children[0];
    const baseLabel = baseNode.edges[0].labels[0];
    const movedLabel = movedNode.edges[0].labels[0];

    expect(movedNode.x).toBeGreaterThan(baseNode.x);
    expect(movedNode.y).toBeGreaterThan(baseNode.y);
    expect(movedLabel.x - movedNode.x).toBeCloseTo(baseLabel.x - baseNode.x, 6);
    expect(movedLabel.y - movedNode.y).toBeCloseTo(baseLabel.y - baseNode.y, 6);
  });

  it('rejects nested model order strategies under INCLUDE_CHILDREN (ELK #1241)', async () => {
    const elk = new ELK();
    await expect(elk.layout({
      id: 'root',
      layoutOptions: {
        'elk.algorithm': 'layered',
        'elk.hierarchyHandling': 'INCLUDE_CHILDREN',
      },
      children: [
        {
          id: 'p',
          width: 30,
          height: 30,
          layoutOptions: { 'elk.layered.cycleBreaking.strategy': 'MODEL_ORDER' },
          children: [{ id: 'n0', width: 30, height: 30 }],
        },
      ],
    })).rejects.toThrow(/UnsupportedConfigurationException/);
  });

  it('rejects backward edges in BF/DF model-order layering (ELK #1218)', async () => {
    const elk = new ELK();
    for (const strategy of ['BF_MODEL_ORDER', 'DF_MODEL_ORDER']) {
      await expect(elk.layout({
        id: 'root',
        layoutOptions: {
          'elk.algorithm': 'layered',
          'elk.layered.layering.strategy': strategy,
          'elk.layered.cycleBreaking.strategy': 'GREEDY',
        },
        children: [
          { id: 'n0', width: 30, height: 30 },
          { id: 'n1', width: 30, height: 30 },
        ],
        edges: [{ id: 'e0', sources: ['n1'], targets: ['n0'] }],
      })).rejects.toThrow(/UnsupportedGraphException/);
    }
  });

  it('produces reproducible SPOrE layouts with explicit randomSeed (ELK #1242)', async () => {
    const elk = new ELK();
    const graph = (algorithm, seed) => ({
      id: 'root',
      layoutOptions: { 'elk.algorithm': algorithm, 'elk.randomSeed': String(seed) },
      children: [
        { id: 'n0', x: 0, y: 0, width: 30, height: 30 },
        { id: 'n1', x: 0, y: 0, width: 30, height: 30 },
        { id: 'n2', x: 0, y: 0, width: 30, height: 30 },
      ],
    });

    for (const algorithm of ['org.eclipse.elk.sporeOverlap', 'org.eclipse.elk.sporeCompaction']) {
      const first = await elk.layout(graph(algorithm, 42));
      const second = await elk.layout(graph(algorithm, 42));
      expect(second.children.map(({ x, y }) => ({ x, y })))
        .toEqual(first.children.map(({ x, y }) => ({ x, y })));
    }
  });

  it('honors explicit backend option and matches NAPI vs WASM bytes fast path with UTF-8', async () => {
    const loadWasm = require('../js/load-wasm.js');
    const wasmBackend = loadWasm();
    expect(typeof wasmBackend.layout_json_bytes).toBe('function');
    const elkNapi = new ELK();
    const elkWasm = new ELK({ backend: wasmBackend });
    expect(elkWasm.backend).toBe(wasmBackend);

    // >256 bytes JSON with multi-byte UTF-8 characters to exercise layout_json_bytes fast path
    const children = [];
    const edges = [];
    for (let i = 0; i < 12; i++) {
      children.push({
        id: `노드_${i}`,
        width: 40,
        height: 30,
        labels: [{ text: `레이블_${i}_αβ`, width: 20, height: 10 }],
      });
      if (i > 0) {
        edges.push({ id: `간선_${i}`, sources: [`노드_${i - 1}`], targets: [`노드_${i}`] });
      }
    }
    const graph = {
      id: 'root',
      layoutOptions: { 'elk.algorithm': 'layered', 'elk.direction': 'RIGHT' },
      children,
      edges,
    };

    const resNapi = await elkNapi.layout(graph);
    const resWasm = await elkWasm.layout(graph);
    expect(resWasm).toEqual(resNapi);

    // Also verify non-empty global layoutOptions through both paths
    const resNapiOpts = await elkNapi.layout(graph, { layoutOptions: { 'elk.spacing.nodeNode': '25' } });
    const resWasmOpts = await elkWasm.layout(graph, { layoutOptions: { 'elk.spacing.nodeNode': '25' } });
    expect(resWasmOpts).toEqual(resNapiOpts);
  });
});
