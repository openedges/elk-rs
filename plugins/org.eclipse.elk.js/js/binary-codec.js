'use strict';

/**
 * Compact binary ELK graph codec (ELKB v1) for zero-DOM JS <-> Rust layout transfer.
 *
 * Pure JS (zero Node builtins — safe for both Node.js and browser bundlers).
 * Reuses pooled scratch arrays and backing buffers across calls (clearing all user
 * object references in `finally` to guarantee zero memory retention).
 * Fails closed (returns undefined) on any construct outside the fast subset so the
 * caller transparently falls back to `layout_json`, guaranteeing 100% parity.
 */

var MAGIC = 0x454C4B42; // "ELKB"
var VERSION = 1;
var STATUS_OK = 1;
var STATUS_FALLBACK_JSON = 2;

var HEADER_BYTES = 40;
var NODE_RECORD_BYTES = 56;
var PORT_RECORD_BYTES = 56;
var EDGE_RECORD_BYTES = 36;
var LABEL_RECORD_BYTES = 64;
var OPTION_RECORD_BYTES = 16;

var FLAG_HAS_X = 1;
var FLAG_HAS_Y = 2;
var FLAG_HAS_W = 4;
var FLAG_HAS_H = 8;

var NONE_U32 = 0xFFFFFFFF;
var SCRATCH_MAX_RETAIN = 4 * 1024 * 1024;
var hasOwn = Object.prototype.hasOwnProperty;

// Reusable scratch buffer + cached views for NAPI.
var napiScratchBuf = null;
var napiScratchDv = null;
var napiScratchU8 = null;

// DataView/Uint8Array views of a WebAssembly.Memory (refreshed on memory.grow). Keyed by the
// memory, so that an instance that the guard of `wasm-stack-guard.js` replaced does not stay
// reachable through them; `_cachedMemory` is the memory of the current instance.
var wasmViewCache = typeof WeakMap !== 'undefined' ? new WeakMap() : null;

// The memory of the current instance: from the guard (`_cachedMemory`, or its `wasm_memory`, marked
// `elkCurrentMemory`, on a copy of a guarded backend) or from the patched glue (`__elk_memory`),
// which read it without a call into WASM. Other backends keep their instance, so their memory is
// kept per backend.
var backendMemories = typeof WeakMap !== 'undefined' ? new WeakMap() : null;
function getWasmViews(backend) {
  var mem = backend._cachedMemory;
  if (!mem && typeof backend.__elk_memory === 'function') {
    mem = backend.__elk_memory();
  }
  if (!mem && backend.wasm_memory.elkCurrentMemory === true) {
    mem = backend.wasm_memory();
  }
  if (!mem) {
    mem = backendMemories ? backendMemories.get(backend) : null;
    if (!mem) {
      mem = backend.wasm_memory();
      if (backendMemories) {
        backendMemories.set(backend, mem);
      }
    }
  }
  var ab = mem.buffer;
  var entry = wasmViewCache ? wasmViewCache.get(mem) : null;
  if (!entry || entry.ab !== ab) {
    entry = { ab: ab, dv: new DataView(ab), u8: new Uint8Array(ab) };
    if (wasmViewCache) {
      wasmViewCache.set(mem, entry);
    }
  }
  return entry;
}

function getNapiScratch(minBytes) {
  if (!napiScratchBuf || napiScratchBuf.byteLength < minBytes) {
    var cap = 16384;
    while (cap < minBytes) {
      cap *= 2;
    }
    napiScratchBuf = new ArrayBuffer(cap);
    napiScratchDv = new DataView(napiScratchBuf);
    napiScratchU8 = new Uint8Array(napiScratchBuf);
  }
  return napiScratchBuf;
}

function maybeShrinkNapiScratch() {
  if (napiScratchBuf && napiScratchBuf.byteLength > SCRATCH_MAX_RETAIN) {
    napiScratchBuf = null;
    napiScratchDv = null;
    napiScratchU8 = null;
  }
}

// Reusable scratch arrays cleared in `finally` after every call (zero retained graph refs).
var pool = {
  nodes: [], nodeIds: [], nodeParents: [], nodeIdOff: [], nodeIdLen: [],
  nodeFlags: [], nodeOptStart: [], nodeOptCount: [],
  nodeX: [], nodeY: [], nodeW: [], nodeH: [],
  nodeExtras: [], nodeOptField: [],

  ports: [], portIds: [], portOwners: [], portIdOff: [], portIdLen: [],
  portFlags: [], portOptStart: [], portOptCount: [],
  portX: [], portY: [], portW: [], portH: [],
  portExtras: [], portOptField: [],

  edges: [], edgeIds: [], edgeContainers: [], edgeIdOff: [], edgeIdLen: [],
  edgeSrcStart: [], edgeSrcCount: [], edgeTgtStart: [], edgeTgtCount: [],
  edgeOptStart: [], edgeOptCount: [], edgeExtras: [], edgeOptField: [],

  endpoints: [],

  labels: [], labelOwners: [], labelIdOff: [], labelIdLen: [],
  labelTextOff: [], labelTextLen: [], labelFlags: [],
  labelOptStart: [], labelOptCount: [],
  labelX: [], labelY: [], labelW: [], labelH: [],
  labelExtras: [], labelOptField: [],

  optKeyOff: [], optKeyLen: [], optValOff: [], optValLen: [],
  strList: [],
  idMap: new Map(),
  optStrCache: new Map(),
  strOff: 0,
  strTotalBytes: 0,
  totalBytes: 0,
};

function clearPool() {
  pool.nodes.length = 0;
  pool.nodeIds.length = 0;
  pool.nodeParents.length = 0;
  pool.nodeIdOff.length = 0;
  pool.nodeIdLen.length = 0;
  pool.nodeFlags.length = 0;
  pool.nodeOptStart.length = 0;
  pool.nodeOptCount.length = 0;
  pool.nodeX.length = 0;
  pool.nodeY.length = 0;
  pool.nodeW.length = 0;
  pool.nodeH.length = 0;
  pool.nodeExtras.length = 0;
  pool.nodeOptField.length = 0;

  if (pool.ports.length > 0) {
    pool.ports.length = 0;
    pool.portIds.length = 0;
    pool.portOwners.length = 0;
    pool.portIdOff.length = 0;
    pool.portIdLen.length = 0;
    pool.portFlags.length = 0;
    pool.portOptStart.length = 0;
    pool.portOptCount.length = 0;
    pool.portX.length = 0;
    pool.portY.length = 0;
    pool.portW.length = 0;
    pool.portH.length = 0;
    pool.portExtras.length = 0;
    pool.portOptField.length = 0;
  }

  if (pool.edges.length > 0) {
    pool.edges.length = 0;
    pool.edgeIds.length = 0;
    pool.edgeContainers.length = 0;
    pool.edgeIdOff.length = 0;
    pool.edgeIdLen.length = 0;
    pool.edgeSrcStart.length = 0;
    pool.edgeSrcCount.length = 0;
    pool.edgeTgtStart.length = 0;
    pool.edgeTgtCount.length = 0;
    pool.edgeOptStart.length = 0;
    pool.edgeOptCount.length = 0;
    pool.edgeExtras.length = 0;
    pool.edgeOptField.length = 0;
  }
  pool.endpoints.length = 0;

  if (pool.labels.length > 0) {
    pool.labels.length = 0;
    pool.labelOwners.length = 0;
    pool.labelIdOff.length = 0;
    pool.labelIdLen.length = 0;
    pool.labelTextOff.length = 0;
    pool.labelTextLen.length = 0;
    pool.labelFlags.length = 0;
    pool.labelOptStart.length = 0;
    pool.labelOptCount.length = 0;
    pool.labelX.length = 0;
    pool.labelY.length = 0;
    pool.labelW.length = 0;
    pool.labelH.length = 0;
    pool.labelExtras.length = 0;
    pool.labelOptField.length = 0;
  }

  if (pool.optKeyOff.length > 0) {
    pool.optKeyOff.length = 0;
    pool.optKeyLen.length = 0;
    pool.optValOff.length = 0;
    pool.optValLen.length = 0;
  }
  pool.strList.length = 0;
  pool.idMap.clear();
  if (pool.optStrCache.size > 0) {
    pool.optStrCache.clear();
  }
  pool.strOff = 0;
  pool.strTotalBytes = 0;
  pool.totalBytes = 0;
}

function isPlainObject(obj) {
  if (obj === null || typeof obj !== 'object' || Array.isArray(obj)) {
    return false;
  }
  var proto = Object.getPrototypeOf(obj);
  if (proto !== Object.prototype && proto !== null) {
    return false;
  }
  if (typeof obj.toJSON === 'function') {
    return false;
  }
  return true;
}

/**
 * Compute exact UTF-8 byte length of `str`, or return -1 if `str` contains a lone
 * UTF-16 surrogate (so the caller falls back to JSON.stringify / serde_json).
 */
function utf8ByteLength(str) {
  var len = str.length;
  var bytes = 0;
  for (var i = 0; i < len; i++) {
    var c = str.charCodeAt(i);
    if (c < 0x80) {
      bytes += 1;
    } else if (c < 0x800) {
      bytes += 2;
    } else if (c >= 0xD800 && c <= 0xDBFF) {
      if (i + 1 >= len) {
        return -1;
      }
      var lo = str.charCodeAt(i + 1);
      if (lo < 0xDC00 || lo > 0xDFFF) {
        return -1;
      }
      i++;
      bytes += 4;
    } else if (c >= 0xDC00 && c <= 0xDFFF) {
      return -1;
    } else {
      bytes += 3;
    }
  }
  return bytes;
}

/**
 * Write UTF-8 bytes of a pre-validated string into `u8` starting at `pos`.
 */
function writeUtf8(str, u8, pos) {
  var len = str.length;
  for (var i = 0; i < len; i++) {
    var c = str.charCodeAt(i);
    if (c < 0x80) {
      u8[pos++] = c;
    } else if (c < 0x800) {
      u8[pos++] = 0xC0 | (c >> 6);
      u8[pos++] = 0x80 | (c & 0x3F);
    } else if (c >= 0xD800 && c <= 0xDBFF) {
      var lo = str.charCodeAt(++i);
      var cp = 0x10000 + ((c - 0xD800) << 10) + (lo - 0xDC00);
      u8[pos++] = 0xF0 | (cp >> 18);
      u8[pos++] = 0x80 | ((cp >> 12) & 0x3F);
      u8[pos++] = 0x80 | ((cp >> 6) & 0x3F);
      u8[pos++] = 0x80 | (cp & 0x3F);
    } else {
      u8[pos++] = 0xE0 | (c >> 12);
      u8[pos++] = 0x80 | ((c >> 6) & 0x3F);
      u8[pos++] = 0x80 | (c & 0x3F);
    }
  }
  return pos;
}

function isAscii(str) {
  for (var i = 0; i < str.length; i++) {
    if (str.charCodeAt(i) >= 0x80) {
      return false;
    }
  }
  return true;
}

function isFallbackOptionKey(key, isNode, isEdge) {
  if (key === 'org.eclipse.elk.json.shapeCoords'
      || key === 'elk.json.shapeCoords'
      || key === 'json.shapeCoords'
      || key === 'shapeCoords'
      || key === 'org.eclipse.elk.json.edgeCoords'
      || key === 'elk.json.edgeCoords'
      || key === 'json.edgeCoords'
      || key === 'edgeCoords') {
    return true;
  }
  if (isNode && (key === 'org.eclipse.elk.insideSelfLoops.activate'
      || key === 'elk.insideSelfLoops.activate'
      || key === 'insideSelfLoops.activate')) {
    return true;
  }
  if (isEdge && (key === 'org.eclipse.elk.insideSelfLoops.yo'
      || key === 'elk.insideSelfLoops.yo'
      || key === 'insideSelfLoops.yo')) {
    return true;
  }
  return false;
}

function optionValueToString(val) {
  var t = typeof val;
  if (t === 'string') {
    return val;
  }
  if (t === 'number') {
    if (!Number.isFinite(val)) {
      return null;
    }
    if (val === 0) {
      return '0';
    }
    var abs = val < 0 ? -val : val;
    if (abs < 1e-6 || abs >= 1e20) {
      return null;
    }
    return String(val);
  }
  if (t === 'boolean') {
    return val ? 'true' : 'false';
  }
  if (val === null) {
    return 'null';
  }
  return null;
}

function isSafePrimitive(val) {
  var t = typeof val;
  if (t === 'string' || t === 'boolean' || val === null) {
    return true;
  }
  return t === 'number' && Number.isFinite(val);
}

function cloneFlatOptions(obj) {
  var copy = {};
  for (var k in obj) {
    if (hasOwn.call(obj, k)) {
      var v = obj[k];
      copy[k] = (typeof v === 'number' && v === 0) ? 0 : v;
    }
  }
  return copy;
}

// Reusable tiny scratch for option return values (avoids 3-element array alloc per element).
var optStartTmp = 0;
var optCountTmp = 0;
var optFieldTmp = 0;

/**
 * Validate and flatten `graph` into `pool`.
 * Returns `true` on success, `false` if ANY construct requires the JSON fallback path.
 */
function collectGraph(graph) {
  if (!isPlainObject(graph)) {
    return false;
  }

  var nodes = pool.nodes;
  var nodeIds = pool.nodeIds;
  var nodeParents = pool.nodeParents;
  var nodeIdOff = pool.nodeIdOff;
  var nodeIdLen = pool.nodeIdLen;
  var nodeFlags = pool.nodeFlags;
  var nodeOptStart = pool.nodeOptStart;
  var nodeOptCount = pool.nodeOptCount;
  var nodeX = pool.nodeX;
  var nodeY = pool.nodeY;
  var nodeW = pool.nodeW;
  var nodeH = pool.nodeH;
  var nodeExtras = pool.nodeExtras;
  var nodeOptField = pool.nodeOptField;

  var ports = pool.ports;
  var portIds = pool.portIds;
  var portOwners = pool.portOwners;
  var portIdOff = pool.portIdOff;
  var portIdLen = pool.portIdLen;
  var portFlags = pool.portFlags;
  var portOptStart = pool.portOptStart;
  var portOptCount = pool.portOptCount;
  var portX = pool.portX;
  var portY = pool.portY;
  var portW = pool.portW;
  var portH = pool.portH;
  var portExtras = pool.portExtras;
  var portOptField = pool.portOptField;

  var edges = pool.edges;
  var edgeIds = pool.edgeIds;
  var edgeContainers = pool.edgeContainers;
  var edgeIdOff = pool.edgeIdOff;
  var edgeIdLen = pool.edgeIdLen;
  var edgeSrcStart = pool.edgeSrcStart;
  var edgeSrcCount = pool.edgeSrcCount;
  var edgeTgtStart = pool.edgeTgtStart;
  var edgeTgtCount = pool.edgeTgtCount;
  var edgeOptStart = pool.edgeOptStart;
  var edgeOptCount = pool.edgeOptCount;
  var edgeExtras = pool.edgeExtras;
  var edgeOptField = pool.edgeOptField;

  var endpoints = pool.endpoints;

  var labels = pool.labels;
  var labelOwners = pool.labelOwners;
  var labelIdOff = pool.labelIdOff;
  var labelIdLen = pool.labelIdLen;
  var labelTextOff = pool.labelTextOff;
  var labelTextLen = pool.labelTextLen;
  var labelFlags = pool.labelFlags;
  var labelOptStart = pool.labelOptStart;
  var labelOptCount = pool.labelOptCount;
  var labelX = pool.labelX;
  var labelY = pool.labelY;
  var labelW = pool.labelW;
  var labelH = pool.labelH;
  var labelExtras = pool.labelExtras;
  var labelOptField = pool.labelOptField;

  var optKeyOff = pool.optKeyOff;
  var optKeyLen = pool.optKeyLen;
  var optValOff = pool.optValOff;
  var optValLen = pool.optValLen;

  var strList = pool.strList;
  var strTotalBytes = 0;
  var idMap = pool.idMap;
  var optStrCache = pool.optStrCache;

  function addStringCached(s) {
    var cached = optStrCache.get(s);
    if (cached !== undefined) {
      return cached;
    }
    var blen = utf8ByteLength(s);
    if (blen < 0) {
      return null;
    }
    var entry = [strTotalBytes, blen];
    strList.push(s);
    strTotalBytes += blen;
    optStrCache.set(s, entry);
    return entry;
  }

  function collectOptions(obj, isNode, isEdge) {
    var hasLO = hasOwn.call(obj, 'layoutOptions');
    var hasP = hasOwn.call(obj, 'properties');
    if (hasLO && hasP) {
      return false;
    }
    if (!hasLO && !hasP) {
      optStartTmp = optKeyOff.length;
      optCountTmp = 0;
      optFieldTmp = 0;
      return true;
    }
    var raw = hasLO ? obj.layoutOptions : obj.properties;
    if (!isPlainObject(raw)) {
      return false;
    }
    var keys = Object.keys(raw);
    if (keys.length > 1) {
      for (var k = 0; k < keys.length; k++) {
        if (!isAscii(keys[k])) {
          return false;
        }
      }
      keys.sort();
    }
    var start = optKeyOff.length;
    for (var i = 0; i < keys.length; i++) {
      var key = keys[i];
      if (key === '__proto__' || isFallbackOptionKey(key, isNode, isEdge)) {
        return false;
      }
      var valStr = optionValueToString(raw[key]);
      if (valStr === null) {
        return false;
      }
      if (isNode && (key === 'org.eclipse.elk.nodeSize.constraints'
          || key === 'elk.nodeSize.constraints'
          || key === 'nodeSize.constraints')) {
        var upper = valStr.toUpperCase();
        if (upper.indexOf('PORTS') !== -1 && upper.indexOf('PORT_LABELS') !== -1) {
          return false;
        }
      }
      var kEntry = addStringCached(key);
      var vEntry = addStringCached(valStr);
      if (kEntry === null || vEntry === null) {
        return false;
      }
      optKeyOff.push(kEntry[0]);
      optKeyLen.push(kEntry[1]);
      optValOff.push(vEntry[0]);
      optValLen.push(vEntry[1]);
    }
    optStartTmp = start;
    optCountTmp = keys.length;
    optFieldTmp = hasLO ? 1 : 2;
    return true;
  }

  function collectLabels(ownerObj, ownerTagged) {
    if (!hasOwn.call(ownerObj, 'labels')) {
      return true;
    }
    var arr = ownerObj.labels;
    if (!Array.isArray(arr)) {
      return false;
    }
    for (var i = 0; i < arr.length; i++) {
      var lobj = arr[i];
      if (!isPlainObject(lobj)) {
        return false;
      }
      var flags = 0;
      var lx = 0, ly = 0, lw = 0, lh = 0;
      var io = 0, il = NONE_U32;
      var to = 0, tl = 0;
      var extras = null;

      for (var key in lobj) {
        if (!hasOwn.call(lobj, key)) continue;
        var val = lobj[key];
        if (key === 'id') {
          if (typeof val !== 'string') return false;
          var bl = utf8ByteLength(val);
          if (bl < 0) return false;
          io = strTotalBytes;
          il = bl;
          strList.push(val);
          strTotalBytes += bl;
        } else if (key === 'text') {
          if (typeof val !== 'string') return false;
          if (val.length > 0) {
            var tbl = utf8ByteLength(val);
            if (tbl < 0) return false;
            to = strTotalBytes;
            tl = tbl;
            strList.push(val);
            strTotalBytes += tbl;
          }
        } else if (key === 'x') {
          if (typeof val !== 'number' || !Number.isFinite(val)) return false;
          flags |= FLAG_HAS_X;
          lx = val === 0 ? 0 : val;
        } else if (key === 'y') {
          if (typeof val !== 'number' || !Number.isFinite(val)) return false;
          flags |= FLAG_HAS_Y;
          ly = val === 0 ? 0 : val;
        } else if (key === 'width') {
          if (typeof val !== 'number' || !Number.isFinite(val)) return false;
          flags |= FLAG_HAS_W;
          lw = val === 0 ? 0 : val;
        } else if (key === 'height') {
          if (typeof val !== 'number' || !Number.isFinite(val)) return false;
          flags |= FLAG_HAS_H;
          lh = val === 0 ? 0 : val;
        } else if (key === 'layoutOptions' || key === 'properties') {
          // Handled via collectOptions
        } else if (key === 'children' || key === 'ports' || key === 'edges' || key === 'labels'
            || key === 'individualSpacings' || key === '__proto__') {
          return false;
        } else {
          if (!isSafePrimitive(val)) return false;
          if (!extras) extras = [];
          extras.push(key);
        }
      }

      if (!collectOptions(lobj, false, false)) return false;

      labels.push(lobj);
      labelOwners.push(ownerTagged);
      labelIdOff.push(io);
      labelIdLen.push(il);
      labelTextOff.push(to);
      labelTextLen.push(tl);
      labelFlags.push(flags);
      labelOptStart.push(optStartTmp);
      labelOptCount.push(optCountTmp);
      labelX.push(lx);
      labelY.push(ly);
      labelW.push(lw);
      labelH.push(lh);
      labelExtras.push(extras);
      labelOptField.push(optFieldTmp);
    }
    return true;
  }

  function collectPorts(nodeObj, nodeIdx) {
    if (!hasOwn.call(nodeObj, 'ports')) {
      return true;
    }
    var arr = nodeObj.ports;
    if (!Array.isArray(arr)) {
      return false;
    }
    for (var i = 0; i < arr.length; i++) {
      var pobj = arr[i];
      if (!isPlainObject(pobj)) {
        return false;
      }
      var pid = pobj.id;
      if (typeof pid !== 'string' || idMap.has(pid)) {
        return false;
      }
      var pbl = utf8ByteLength(pid);
      if (pbl < 0) {
        return false;
      }
      var flags = 0;
      var px = 0, py = 0, pw = 0, ph = 0;
      var extras = null;

      for (var key in pobj) {
        if (!hasOwn.call(pobj, key)) continue;
        var val = pobj[key];
        if (key === 'id' || key === 'labels' || key === 'layoutOptions' || key === 'properties') {
          // Handled separately
        } else if (key === 'x') {
          if (typeof val !== 'number' || !Number.isFinite(val)) return false;
          flags |= FLAG_HAS_X;
          px = val === 0 ? 0 : val;
        } else if (key === 'y') {
          if (typeof val !== 'number' || !Number.isFinite(val)) return false;
          flags |= FLAG_HAS_Y;
          py = val === 0 ? 0 : val;
        } else if (key === 'width') {
          if (typeof val !== 'number' || !Number.isFinite(val)) return false;
          flags |= FLAG_HAS_W;
          pw = val === 0 ? 0 : val;
        } else if (key === 'height') {
          if (typeof val !== 'number' || !Number.isFinite(val)) return false;
          flags |= FLAG_HAS_H;
          ph = val === 0 ? 0 : val;
        } else if (key === 'children' || key === 'ports' || key === 'edges'
            || key === 'individualSpacings' || key === '__proto__') {
          return false;
        } else {
          if (!isSafePrimitive(val)) return false;
          if (!extras) extras = [];
          extras.push(key);
        }
      }

      if (!collectOptions(pobj, false, false)) return false;

      var portIdx = ports.length;
      var pio = strTotalBytes;
      strList.push(pid);
      strTotalBytes += pbl;

      ports.push(pobj);
      portIds.push(pid);
      portOwners.push(nodeIdx);
      portIdOff.push(pio);
      portIdLen.push(pbl);
      portFlags.push(flags);
      portOptStart.push(optStartTmp);
      portOptCount.push(optCountTmp);
      portX.push(px);
      portY.push(py);
      portW.push(pw);
      portH.push(ph);
      portExtras.push(extras);
      portOptField.push(optFieldTmp);

      idMap.set(pid, ((portIdx << 1) | 1) >>> 0);

      if (!collectLabels(pobj, (((portIdx << 2) | 1) >>> 0))) {
        return false;
      }
    }
    return true;
  }

  function collectNode(nobj, parentIdx) {
    if (!isPlainObject(nobj)) {
      return false;
    }
    var nid = nobj.id;
    if (typeof nid !== 'string' || idMap.has(nid)) {
      return false;
    }
    var nbl = utf8ByteLength(nid);
    if (nbl < 0) {
      return false;
    }

    var flags = 0;
    var nx = 0, ny = 0, nw = 0, nh = 0;
    var extras = null;

    for (var key in nobj) {
      if (!hasOwn.call(nobj, key)) continue;
      var val = nobj[key];
      if (key === 'id' || key === 'children' || key === 'ports' || key === 'edges'
          || key === 'labels' || key === 'layoutOptions' || key === 'properties') {
        // Handled separately
      } else if (key === 'x') {
        if (typeof val !== 'number' || !Number.isFinite(val)) return false;
        flags |= FLAG_HAS_X;
        nx = val === 0 ? 0 : val;
      } else if (key === 'y') {
        if (typeof val !== 'number' || !Number.isFinite(val)) return false;
        flags |= FLAG_HAS_Y;
        ny = val === 0 ? 0 : val;
      } else if (key === 'width') {
        if (typeof val !== 'number' || !Number.isFinite(val)) return false;
        flags |= FLAG_HAS_W;
        nw = val === 0 ? 0 : val;
      } else if (key === 'height') {
        if (typeof val !== 'number' || !Number.isFinite(val)) return false;
        flags |= FLAG_HAS_H;
        nh = val === 0 ? 0 : val;
      } else if (key === 'individualSpacings' || key === '__proto__') {
        return false;
      } else {
        if (!isSafePrimitive(val)) return false;
        if (!extras) extras = [];
        extras.push(key);
      }
    }

    if (!collectOptions(nobj, true, false)) return false;

    var nodeIdx = nodes.length;
    var nio = strTotalBytes;
    strList.push(nid);
    strTotalBytes += nbl;

    nodes.push(nobj);
    nodeIds.push(nid);
    nodeParents.push(parentIdx);
    nodeIdOff.push(nio);
    nodeIdLen.push(nbl);
    nodeFlags.push(flags);
    nodeOptStart.push(optStartTmp);
    nodeOptCount.push(optCountTmp);
    nodeX.push(nx);
    nodeY.push(ny);
    nodeW.push(nw);
    nodeH.push(nh);
    nodeExtras.push(extras);
    nodeOptField.push(optFieldTmp);

    idMap.set(nid, (nodeIdx << 1) >>> 0);

    if (!collectPorts(nobj, nodeIdx)) {
      return false;
    }
    if (!collectLabels(nobj, (nodeIdx << 2) >>> 0)) {
      return false;
    }
    if (hasOwn.call(nobj, 'children')) {
      var children = nobj.children;
      if (!Array.isArray(children)) {
        return false;
      }
      for (var c = 0; c < children.length; c++) {
        if (!collectNode(children[c], nodeIdx)) {
          return false;
        }
      }
    }
    return true;
  }

  // Pass 1: nodes, ports, and node/port labels in DFS pre-order.
  if (!collectNode(graph, NONE_U32)) {
    return false;
  }

  if (nodes.length > 0x3FFFFFFF || ports.length > 0x3FFFFFFF) {
    return false;
  }

  // Pass 2: edges in DFS pre-order.
  for (var ni = 0; ni < nodes.length; ni++) {
    var nobj = nodes[ni];
    if (!hasOwn.call(nobj, 'edges')) {
      continue;
    }
    var earr = nobj.edges;
    if (!Array.isArray(earr)) {
      return false;
    }
    for (var ei = 0; ei < earr.length; ei++) {
      var eobj = earr[ei];
      if (!isPlainObject(eobj)) {
        return false;
      }
      var eid = eobj.id;
      if (typeof eid !== 'string') {
        return false;
      }
      var srcs = eobj.sources;
      var tgts = eobj.targets;
      if (!Array.isArray(srcs) || srcs.length === 0 || !Array.isArray(tgts) || tgts.length === 0) {
        return false;
      }
      var ebl = utf8ByteLength(eid);
      if (ebl < 0) {
        return false;
      }

      var eExtras = null;
      for (var key in eobj) {
        if (!hasOwn.call(eobj, key)) continue;
        if (key === 'id' || key === 'sources' || key === 'targets'
            || key === 'labels' || key === 'layoutOptions' || key === 'properties') {
          // Handled separately
        } else if (key === 'sections' || key === 'junctionPoints' || key === 'container'
            || key === 'source' || key === 'target' || key === 'sourcePort' || key === 'targetPort'
            || key === 'sourcePoint' || key === 'targetPoint' || key === 'bendPoints'
            || key === 'individualSpacings' || key === '__proto__') {
          return false;
        } else {
          if (!isSafePrimitive(eobj[key])) return false;
          if (!eExtras) eExtras = [];
          eExtras.push(key);
        }
      }

      var srcStart = endpoints.length;
      for (var s = 0; s < srcs.length; s++) {
        var sid = srcs[s];
        if (typeof sid !== 'string') return false;
        var st = idMap.get(sid);
        if (st === undefined) return false;
        endpoints.push(st);
      }
      var tgtStart = endpoints.length;
      for (var t = 0; t < tgts.length; t++) {
        var tid = tgts[t];
        if (typeof tid !== 'string') return false;
        var tt = idMap.get(tid);
        if (tt === undefined) return false;
        endpoints.push(tt);
      }

      if (!collectOptions(eobj, false, true)) return false;

      var edgeIdx = edges.length;
      var eio = strTotalBytes;
      strList.push(eid);
      strTotalBytes += ebl;

      edges.push(eobj);
      edgeIds.push(eid);
      edgeContainers.push(ni);
      edgeIdOff.push(eio);
      edgeIdLen.push(ebl);
      edgeSrcStart.push(srcStart);
      edgeSrcCount.push(srcs.length);
      edgeTgtStart.push(tgtStart);
      edgeTgtCount.push(tgts.length);
      edgeOptStart.push(optStartTmp);
      edgeOptCount.push(optCountTmp);
      edgeExtras.push(eExtras);
      edgeOptField.push(optFieldTmp);

      if (!collectLabels(eobj, (((edgeIdx << 2) | 2) >>> 0))) {
        return false;
      }
    }
  }

  var strOff = HEADER_BYTES
    + nodes.length * NODE_RECORD_BYTES
    + ports.length * PORT_RECORD_BYTES
    + edges.length * EDGE_RECORD_BYTES
    + endpoints.length * 4
    + labels.length * LABEL_RECORD_BYTES
    + optKeyOff.length * OPTION_RECORD_BYTES;
  var totalBytes = strOff + strTotalBytes;
  if (totalBytes > 0x7FFFFFFF) {
    return false;
  }

  pool.strOff = strOff;
  pool.strTotalBytes = strTotalBytes;
  pool.totalBytes = totalBytes;
  return true;
}

function writeBinaryRequest(dv, u8, baseOffset) {
  var nodeCount = pool.nodes.length;
  var portCount = pool.ports.length;
  var edgeCount = pool.edges.length;
  var labelCount = pool.labels.length;
  var endpointCount = pool.endpoints.length;
  var optionCount = pool.optKeyOff.length;

  dv.setUint32(baseOffset, MAGIC, true);
  dv.setUint32(baseOffset + 4, VERSION, true);
  dv.setUint32(baseOffset + 8, nodeCount, true);
  dv.setUint32(baseOffset + 12, portCount, true);
  dv.setUint32(baseOffset + 16, edgeCount, true);
  dv.setUint32(baseOffset + 20, labelCount, true);
  dv.setUint32(baseOffset + 24, endpointCount, true);
  dv.setUint32(baseOffset + 28, optionCount, true);
  dv.setUint32(baseOffset + 32, pool.strOff, true);
  dv.setUint32(baseOffset + 36, pool.strTotalBytes, true);

  var off = baseOffset + HEADER_BYTES;
  var nodeParents = pool.nodeParents;
  var nodeIdOff = pool.nodeIdOff;
  var nodeIdLen = pool.nodeIdLen;
  var nodeFlags = pool.nodeFlags;
  var nodeOptStart = pool.nodeOptStart;
  var nodeOptCount = pool.nodeOptCount;
  var nodeX = pool.nodeX;
  var nodeY = pool.nodeY;
  var nodeW = pool.nodeW;
  var nodeH = pool.nodeH;
  for (var i = 0; i < nodeCount; i++) {
    dv.setUint32(off, nodeParents[i], true);
    dv.setUint32(off + 4, nodeIdOff[i], true);
    dv.setUint32(off + 8, nodeIdLen[i], true);
    dv.setUint32(off + 12, nodeFlags[i], true);
    dv.setUint32(off + 16, nodeOptStart[i], true);
    dv.setUint32(off + 20, nodeOptCount[i], true);
    dv.setFloat64(off + 24, nodeX[i], true);
    dv.setFloat64(off + 32, nodeY[i], true);
    dv.setFloat64(off + 40, nodeW[i], true);
    dv.setFloat64(off + 48, nodeH[i], true);
    off += NODE_RECORD_BYTES;
  }

  for (var i = 0; i < portCount; i++) {
    dv.setUint32(off, pool.portOwners[i], true);
    dv.setUint32(off + 4, pool.portIdOff[i], true);
    dv.setUint32(off + 8, pool.portIdLen[i], true);
    dv.setUint32(off + 12, pool.portFlags[i], true);
    dv.setUint32(off + 16, pool.portOptStart[i], true);
    dv.setUint32(off + 20, pool.portOptCount[i], true);
    dv.setFloat64(off + 24, pool.portX[i], true);
    dv.setFloat64(off + 32, pool.portY[i], true);
    dv.setFloat64(off + 40, pool.portW[i], true);
    dv.setFloat64(off + 48, pool.portH[i], true);
    off += PORT_RECORD_BYTES;
  }

  var edgeContainers = pool.edgeContainers;
  var edgeIdOff = pool.edgeIdOff;
  var edgeIdLen = pool.edgeIdLen;
  var edgeSrcStart = pool.edgeSrcStart;
  var edgeSrcCount = pool.edgeSrcCount;
  var edgeTgtStart = pool.edgeTgtStart;
  var edgeTgtCount = pool.edgeTgtCount;
  var edgeOptStart = pool.edgeOptStart;
  var edgeOptCount = pool.edgeOptCount;
  for (var i = 0; i < edgeCount; i++) {
    dv.setUint32(off, edgeContainers[i], true);
    dv.setUint32(off + 4, edgeIdOff[i], true);
    dv.setUint32(off + 8, edgeIdLen[i], true);
    dv.setUint32(off + 12, edgeSrcStart[i], true);
    dv.setUint32(off + 16, edgeSrcCount[i], true);
    dv.setUint32(off + 20, edgeTgtStart[i], true);
    dv.setUint32(off + 24, edgeTgtCount[i], true);
    dv.setUint32(off + 28, edgeOptStart[i], true);
    dv.setUint32(off + 32, edgeOptCount[i], true);
    off += EDGE_RECORD_BYTES;
  }

  var endpoints = pool.endpoints;
  for (var i = 0; i < endpointCount; i++) {
    dv.setUint32(off, endpoints[i], true);
    off += 4;
  }

  for (var i = 0; i < labelCount; i++) {
    dv.setUint32(off, pool.labelOwners[i], true);
    dv.setUint32(off + 4, pool.labelIdOff[i], true);
    dv.setUint32(off + 8, pool.labelIdLen[i], true);
    dv.setUint32(off + 12, pool.labelTextOff[i], true);
    dv.setUint32(off + 16, pool.labelTextLen[i], true);
    dv.setUint32(off + 20, pool.labelFlags[i], true);
    dv.setUint32(off + 24, pool.labelOptStart[i], true);
    dv.setUint32(off + 28, pool.labelOptCount[i], true);
    dv.setFloat64(off + 32, pool.labelX[i], true);
    dv.setFloat64(off + 40, pool.labelY[i], true);
    dv.setFloat64(off + 48, pool.labelW[i], true);
    dv.setFloat64(off + 56, pool.labelH[i], true);
    off += LABEL_RECORD_BYTES;
  }

  for (var i = 0; i < optionCount; i++) {
    dv.setUint32(off, pool.optKeyOff[i], true);
    dv.setUint32(off + 4, pool.optKeyLen[i], true);
    dv.setUint32(off + 8, pool.optValOff[i], true);
    dv.setUint32(off + 12, pool.optValLen[i], true);
    off += OPTION_RECORD_BYTES;
  }

  var strList = pool.strList;
  var strPos = baseOffset + pool.strOff;
  for (var i = 0; i < strList.length; i++) {
    strPos = writeUtf8(strList[i], u8, strPos);
  }
}

function copyExtras(dst, src, extras) {
  for (var i = 0; i < extras.length; i++) {
    var k = extras[i];
    var v = src[k];
    dst[k] = (typeof v === 'number' && v === 0) ? 0 : v;
  }
}

function copyOptField(dst, src, optField) {
  if (optField === 1) {
    dst.layoutOptions = cloneFlatOptions(src.layoutOptions);
  } else if (optField === 2) {
    dst.properties = cloneFlatOptions(src.properties);
  }
}

// The layout writes a coordinate that is not finite as NaN; the JSON output has `null`
// there, which is what `JSON.stringify` writes for such a number in elkjs.
function readNumber(dv, off) {
  var value = dv.getFloat64(off, true);
  return value === value ? value : null;
}

function decodeBinaryResponse(dv, baseOffset, byteLength) {
  if (baseOffset < 0 || byteLength < 4 || baseOffset + byteLength > dv.byteLength) {
    throw new Error('Truncated binary layout response.');
  }
  var end = baseOffset + byteLength;
  var status = dv.getUint32(baseOffset, true);
  if (status === STATUS_FALLBACK_JSON) {
    return undefined;
  }
  if (status !== STATUS_OK) {
    throw new Error('Unexpected binary layout status: ' + status);
  }

  var nodes = pool.nodes;
  var nodeCount = nodes.length;
  var ports = pool.ports;
  var portCount = ports.length;
  var edges = pool.edges;
  var edgeCount = edges.length;
  var labels = pool.labels;
  var labelCount = labels.length;
  var nodeIds = pool.nodeIds;
  var portIds = pool.portIds;

  var fixedBytes = 4 + (nodeCount + portCount + labelCount) * 32 + edgeCount * 12;
  if (baseOffset + fixedBytes > end) {
    throw new Error('Truncated binary layout response body.');
  }

  // 1. Reconstruct node objects.
  var outNodes = new Array(nodeCount);
  var off = baseOffset + 4;
  for (var i = 0; i < nodeCount; i++) {
    var orig = nodes[i];
    var outNode = {
      id: nodeIds[i],
      x: readNumber(dv, off),
      y: readNumber(dv, off + 8),
      width: readNumber(dv, off + 16),
      height: readNumber(dv, off + 24),
    };
    off += 32;
    if (pool.nodeOptField[i] !== 0) {
      copyOptField(outNode, orig, pool.nodeOptField[i]);
    }
    if (pool.nodeExtras[i] !== null) {
      copyExtras(outNode, orig, pool.nodeExtras[i]);
    }
    if (hasOwn.call(orig, 'children')) {
      outNode.children = [];
    }
    if (hasOwn.call(orig, 'ports')) {
      outNode.ports = [];
    }
    if (hasOwn.call(orig, 'edges')) {
      outNode.edges = [];
    }
    if (hasOwn.call(orig, 'labels')) {
      outNode.labels = [];
    }
    outNodes[i] = outNode;
    var parentIdx = pool.nodeParents[i];
    if (parentIdx !== NONE_U32) {
      outNodes[parentIdx].children.push(outNode);
    }
  }

  // 2. Reconstruct port objects and attach to owner nodes.
  var outPorts = portCount > 0 ? new Array(portCount) : null;
  for (var i = 0; i < portCount; i++) {
    var orig = ports[i];
    var outPort = {
      id: portIds[i],
      x: readNumber(dv, off),
      y: readNumber(dv, off + 8),
      width: readNumber(dv, off + 16),
      height: readNumber(dv, off + 24),
    };
    off += 32;
    if (pool.portOptField[i] !== 0) {
      copyOptField(outPort, orig, pool.portOptField[i]);
    }
    if (pool.portExtras[i] !== null) {
      copyExtras(outPort, orig, pool.portExtras[i]);
    }
    if (hasOwn.call(orig, 'labels')) {
      outPort.labels = [];
    }
    outPorts[i] = outPort;
    outNodes[pool.portOwners[i]].ports.push(outPort);
  }

  // 3. Read label coordinates (attached after edges are reconstructed).
  var outLabels = labelCount > 0 ? new Array(labelCount) : null;
  for (var i = 0; i < labelCount; i++) {
    var orig = labels[i];
    var outLabel = {
      x: readNumber(dv, off),
      y: readNumber(dv, off + 8),
      width: readNumber(dv, off + 16),
      height: readNumber(dv, off + 24),
    };
    off += 32;
    if (hasOwn.call(orig, 'id')) {
      outLabel.id = orig.id;
    }
    if (hasOwn.call(orig, 'text')) {
      outLabel.text = orig.text;
    }
    if (pool.labelOptField[i] !== 0) {
      copyOptField(outLabel, orig, pool.labelOptField[i]);
    }
    if (pool.labelExtras[i] !== null) {
      copyExtras(outLabel, orig, pool.labelExtras[i]);
    }
    outLabels[i] = outLabel;
  }

  // 4. Reconstruct edge objects (sections, bendPoints, junctionPoints, container).
  var outEdges = edgeCount > 0 ? new Array(edgeCount) : null;
  var edgeIds = pool.edgeIds;
  var edgeContainers = pool.edgeContainers;
  for (var i = 0; i < edgeCount; i++) {
    if (off + 12 > end) {
      throw new Error('Truncated binary edge header.');
    }
    var orig = edges[i];
    var eid = edgeIds[i];
    var containerIdx = dv.getUint32(off, true);
    var secCount = dv.getUint32(off + 4, true);
    var jpCount = dv.getUint32(off + 8, true);
    off += 12;

    var outEdge = {
      id: eid,
      sources: orig.sources.slice(),
      targets: orig.targets.slice(),
    };
    if (containerIdx !== NONE_U32) {
      if (containerIdx >= nodeCount) {
        throw new Error('Binary edge container index out of bounds.');
      }
      outEdge.container = nodeIds[containerIdx];
    }
    if (secCount > 0) {
      if (secCount * 44 > end - off) {
        throw new Error('Truncated binary edge sections.');
      }
      var sections = new Array(secCount);
      for (var s = 0; s < secCount; s++) {
        if (off + 44 > end) {
          throw new Error('Truncated binary edge section header.');
        }
        var sx = readNumber(dv, off);
        var sy = readNumber(dv, off + 8);
        var ex = readNumber(dv, off + 16);
        var ey = readNumber(dv, off + 24);
        var incTagged = dv.getUint32(off + 32, true);
        var outTagged = dv.getUint32(off + 36, true);
        var bendCount = dv.getUint32(off + 40, true);
        off += 44;

        var sec = {
          id: eid + '_s' + s,
          startPoint: { x: sx, y: sy },
          endPoint: { x: ex, y: ey },
        };
        if (bendCount > 0) {
          if (bendCount * 16 > end - off) {
            throw new Error('Truncated binary bend points.');
          }
          var bends = new Array(bendCount);
          for (var b = 0; b < bendCount; b++) {
            bends[b] = {
              x: readNumber(dv, off),
              y: readNumber(dv, off + 8),
            };
            off += 16;
          }
          sec.bendPoints = bends;
        }
        if (incTagged !== NONE_U32) {
          var incIdx = incTagged >>> 1;
          if ((incTagged & 1) === 0) {
            if (incIdx >= nodeCount) {
              throw new Error('Binary section incomingShape node index out of bounds.');
            }
            sec.incomingShape = nodeIds[incIdx];
          } else {
            if (incIdx >= portCount) {
              throw new Error('Binary section incomingShape port index out of bounds.');
            }
            sec.incomingShape = portIds[incIdx];
          }
        }
        if (outTagged !== NONE_U32) {
          var outIdx = outTagged >>> 1;
          if ((outTagged & 1) === 0) {
            if (outIdx >= nodeCount) {
              throw new Error('Binary section outgoingShape node index out of bounds.');
            }
            sec.outgoingShape = nodeIds[outIdx];
          } else {
            if (outIdx >= portCount) {
              throw new Error('Binary section outgoingShape port index out of bounds.');
            }
            sec.outgoingShape = portIds[outIdx];
          }
        }
        sections[s] = sec;
      }
      outEdge.sections = sections;
    }
    if (jpCount > 0) {
      if (jpCount * 16 > end - off) {
        throw new Error('Truncated binary junction points.');
      }
      var jps = new Array(jpCount);
      for (var j = 0; j < jpCount; j++) {
        jps[j] = {
          x: readNumber(dv, off),
          y: readNumber(dv, off + 8),
        };
        off += 16;
      }
      outEdge.junctionPoints = jps;
    }
    if (pool.edgeOptField[i] !== 0) {
      copyOptField(outEdge, orig, pool.edgeOptField[i]);
    }
    if (pool.edgeExtras[i] !== null) {
      copyExtras(outEdge, orig, pool.edgeExtras[i]);
    }
    if (hasOwn.call(orig, 'labels')) {
      outEdge.labels = [];
    }
    outEdges[i] = outEdge;
    outNodes[edgeContainers[i]].edges.push(outEdge);
  }
  if (off !== end) {
    throw new Error('Unexpected trailing bytes in binary layout response.');
  }

  // 5. Attach labels to their owner nodes, ports, and edges.
  for (var i = 0; i < labelCount; i++) {
    var ownerTagged = pool.labelOwners[i];
    var ownerKind = ownerTagged & 3;
    var ownerIdx = ownerTagged >>> 2;
    if (ownerKind === 0) {
      outNodes[ownerIdx].labels.push(outLabels[i]);
    } else if (ownerKind === 1) {
      outPorts[ownerIdx].labels.push(outLabels[i]);
    } else {
      outEdges[ownerIdx].labels.push(outLabels[i]);
    }
  }

  return outNodes[0];
}

function hasWasmBinaryIo(backend) {
  return typeof backend.layout_binary_io === 'function'
    && typeof backend.wasm_memory === 'function'
    && typeof backend.io_input_ptr === 'function'
    && typeof backend.io_output_ptr === 'function';
}

function supportsBinary(backend) {
  if (!backend) return false;
  return typeof backend._tryLayoutBinary === 'function'
    || typeof backend.layout_binary === 'function'
    || hasWasmBinaryIo(backend);
}

var poolInUse = false;

/**
 * Attempt zero-DOM binary layout on `backend`.
 *
 * Returns a laid-out JS graph object, or `undefined` if `graph` or `backend` requires
 * the `layout_json` fallback path. Throws synchronously on layout/engine errors.
 */
function tryLayoutBinary(backend, graph) {
  if (!backend) {
    return undefined;
  }
  if (typeof backend._tryLayoutBinary === 'function') {
    return backend._tryLayoutBinary(graph);
  }
  var isWasm = hasWasmBinaryIo(backend);
  if (!isWasm && typeof backend.layout_binary !== 'function') {
    return undefined;
  }
  if (poolInUse) {
    return undefined;
  }
  poolInUse = true;
  try {
    if (!collectGraph(graph)) {
      return undefined;
    }
    if (isWasm) {
      var inPtr = backend.io_input_ptr(pool.totalBytes);
      var views = getWasmViews(backend);
      writeBinaryRequest(views.dv, views.u8, inPtr);
      var outLen = backend.layout_binary_io(pool.totalBytes);
      var outPtr = backend.io_output_ptr();
      views = getWasmViews(backend);
      return decodeBinaryResponse(views.dv, outPtr, outLen);
    }
    var scratch = getNapiScratch(pool.totalBytes);
    writeBinaryRequest(napiScratchDv, napiScratchU8, 0);
    var outBuf = backend.layout_binary(new Uint8Array(scratch, 0, pool.totalBytes));
    return decodeBinaryResponse(new DataView(outBuf.buffer, outBuf.byteOffset, outBuf.byteLength), 0, outBuf.byteLength);
  } finally {
    clearPool();
    maybeShrinkNapiScratch();
    poolInUse = false;
  }
}

module.exports = {
  supportsBinary: supportsBinary,
  tryLayoutBinary: tryLayoutBinary,
};
