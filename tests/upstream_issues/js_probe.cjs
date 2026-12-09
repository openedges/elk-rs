// Lays out one JSON graph with elkjs or with elk-rs and prints `LAYOUT <graph>` or `ERROR <message>`.
//
//     node tests/upstream_issues/js_probe.cjs elkjs <input.json>
//     node tests/upstream_issues/js_probe.cjs elk-rs <input.json>
//
// `elkjs` is the exact `elkjs` devDependency of plugins/org.eclipse.elk.js (`npm install` there
// first). `elk-rs` is the local package in plugins/org.eclipse.elk.js, which uses the native addon
// that `sh build.sh` puts into `dist/` (rebuild it after a change of the Rust sources). Used by
// tests/upstream_issues/verify.py, which runs one process for every run of a case so that a
// layout that does not finish can be stopped.
'use strict';

const fs = require('fs');
const path = require('path');

const jsPackage = path.resolve(__dirname, '../../plugins/org.eclipse.elk.js');
const [engine, input] = process.argv.slice(2);
const ELK =
  engine === 'elkjs'
    ? require(require.resolve('elkjs/lib/elk.bundled.js', { paths: [jsPackage] }))
    : require(path.join(jsPackage, 'js/index.js'));

const graph = JSON.parse(fs.readFileSync(input, 'utf8'));
new ELK()
  .layout(graph)
  .then((result) => console.log('LAYOUT ' + JSON.stringify(result)))
  .catch((error) => {
    const text = error && (error.message || String(error));
    console.log('ERROR ' + String(text).replace(/\n/g, ' '));
  });
