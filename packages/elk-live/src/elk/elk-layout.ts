import type { ElkNode } from './elk-types';

// The WASM glue, as `plugins/org.eclipse.elk.js/scripts/patch-wasm-glue.js` leaves it: it can
// replace its instance after a failed layout (`setup.mjs` copies it from that package's `dist`).
export interface ElkWasm {
  layout_json(graphJson: string, optionsJson: string): string;
  wasm_exports?(): { __stack_pointer?: { value: number } };
  __elk_reinstantiate?(synchronous: boolean): unknown;
  __elk_replacing?(): Promise<unknown> | null;
  __elk_failed?(): boolean;
  __elk_stack_top?(): number | null;
  __elk_failure?(): unknown;
}

let wasm: ElkWasm | null = null;

let initPromise: Promise<void> | null = null;

export async function initElk(): Promise<void> {
  if (wasm) return;
  if (initPromise) return initPromise;

  initPromise = (async () => {
    const mod = await import('../wasm/org_eclipse_elk_wasm.js');
    await mod.default();
    wasm = mod;
  })().catch((error) => {
    // The next layout tries again (for example after a failed download).
    initPromise = null;
    throw error;
  });

  return initPromise;
}

// Whether a call that threw stopped the WASM code in the middle, by the rule of the package's
// `js/wasm-stack-guard.js` (which Vite cannot load here, as it is CommonJS outside this project):
// a trap or a stack overflow always, another exception when it left the stack pointer away from
// where it is between calls. An error that the Rust code returns keeps the instance.
function stoppedWasm(mod: ElkWasm, error: unknown): boolean {
  const name = (error as { name?: unknown } | null)?.name;
  if (name === 'RuntimeError' || name === 'RangeError' || name === 'InternalError') {
    return true;
  }
  try {
    const top = mod.__elk_stack_top?.();
    const pointer = mod.wasm_exports?.().__stack_pointer;
    return top != null && pointer != null && pointer.value !== top;
  } catch {
    return true;
  }
}

function notReplaced(mod: ElkWasm): Error {
  return new Error('The WASM module could not be replaced after a failed layout.', {
    cause: mod.__elk_failure?.(),
  });
}

/**
 * Lays out `graphJson` with the glue `mod`. A layout that fails in WASM ends in a trap or a stack
 * overflow, which runs none of the rest of the Rust code: after a few hundred of them every layout
 * failed. The glue replaces the instance then, and the next layout waits for the new one.
 */
export async function layoutWith(mod: ElkWasm, graphJson: string, optionsJson: string): Promise<string> {
  const replacing = mod.__elk_replacing?.();
  if (replacing) {
    await replacing.catch(() => undefined);
  }
  // The replacement failed: try again, twice at most, as the one awaited first may be the
  // replacement that another layout started.
  for (let attempt = 0; mod.__elk_failed?.(); attempt++) {
    if (attempt === 2) {
      throw notReplaced(mod);
    }
    try {
      await mod.__elk_reinstantiate?.(false);
    } catch {
      // Checked above.
    }
  }
  try {
    return mod.layout_json(graphJson, optionsJson);
  } catch (error) {
    if (mod.__elk_reinstantiate && stoppedWasm(mod, error)) {
      // The error of the layout is the one to show; the next layout reports a failed replacement.
      try {
        Promise.resolve(mod.__elk_reinstantiate(false)).catch(() => undefined);
      } catch {
        // As above.
      }
    }
    throw error;
  }
}

export async function layoutGraph(graph: ElkNode): Promise<ElkNode> {
  await initElk();
  const graphJson = JSON.stringify(graph);
  return JSON.parse(await layoutWith(wasm!, graphJson, '{}'));
}
