#!/usr/bin/env node
/**
 * Setup script for elk-rs-live: copies WASM files and images from the main project.
 */
import { cpSync, mkdirSync, existsSync, readFileSync } from 'fs';
import { resolve, dirname } from 'path';
import { fileURLToPath } from 'url';

const __dirname = dirname(fileURLToPath(import.meta.url));
const root = resolve(__dirname, '../..');

function copyIfExists(src, dest) {
  if (existsSync(src)) {
    mkdirSync(dirname(dest), { recursive: true });
    cpSync(src, dest, { recursive: true });
    console.log(`  ${src} → ${dest}`);
  } else {
    console.warn(`  WARN: ${src} not found`);
  }
}

console.log('Setting up elk-rs-live...\n');

// Copy WASM files
console.log('Copying WASM files:');
const wasmDir = resolve(root, 'plugins/org.eclipse.elk.js/dist/wasm');
const wasmDest = resolve(__dirname, 'src/wasm');
// Without `scripts/patch-wasm-glue.js` (which `sh build.sh` runs there), the editor cannot replace
// the WASM instance after failed layouts, and every layout fails after a few hundred of them. Also
// checked in `src/wasm`, which may hold an earlier copy when there is nothing to copy.
// What `scripts/publish_npm.sh` requires of the web glue.
const PATCHED = ['// Added by scripts/patch-wasm-glue.js', '__elk_reinstantiate', '__elk_replacing',
  '__elk_failed', '__elk_memory', '__elk_stack_top', '__elk_failure', '    elkRecordStackTop();'];
function refuseUnpatched(glue) {
  if (!existsSync(glue)) {
    return;
  }
  const text = readFileSync(glue, 'utf8');
  const missing = PATCHED.filter((part) => !text.includes(part));
  if (missing.length > 0) {
    console.error(`  ERROR: ${glue} is not patched (missing: ${missing.join(', ')}); run `
      + '"node scripts/patch-wasm-glue.js dist" in plugins/org.eclipse.elk.js (or "sh build.sh" '
      + 'there), then this script again');
    process.exit(1);
  }
}
refuseUnpatched(resolve(wasmDir, 'org_eclipse_elk_wasm.js'));
for (const f of ['org_eclipse_elk_wasm.js', 'org_eclipse_elk_wasm_bg.wasm', 'org_eclipse_elk_wasm.d.ts']) {
  copyIfExists(resolve(wasmDir, f), resolve(wasmDest, f));
}
refuseUnpatched(resolve(wasmDest, 'org_eclipse_elk_wasm.js'));

// Copy images
console.log('\nCopying images:');
const imgSrc = resolve(root, 'external/elk-live/client/app/img');
const imgDest = resolve(__dirname, 'public/img');
if (existsSync(imgSrc)) {
  cpSync(imgSrc, imgDest, { recursive: true });
  console.log(`  ${imgSrc} → ${imgDest}`);
} else {
  console.warn(`  WARN: ${imgSrc} not found`);
}

console.log('\nSetup complete.');
