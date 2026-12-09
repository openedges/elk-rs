<!--
upstream: kieler/elkjs
status: draft, not filed
verified: 2026-12-09 with ELK 0.12.2 (cd287dc2), elkjs 0.12.2, elk-rs 0.12.7
cases: missing-algorithms_topdownpacking, missing-algorithms_vertiflex, missing-algorithms_disco_control
priority: low
-->
# `topdownpacking` and `vertiflex` are not available in elkjs 0.12.2 (ELK Java 0.12.2 has both)

**Version:** elkjs 0.12.2 (ELK 0.12.2) · **Area:** build and algorithm registration (`build.gradle`, `ElkJs.java`, `elk-api.js`)

## Summary

ELK Java 0.12.2 has two layout algorithms that elkjs 0.12.2 does not have:

| Algorithm | In ELK Java since | In elkjs |
|---|---|---|
| `org.eclipse.elk.topdownpacking` | v0.9.0 (eclipse-elk/elk#843, "Topdown Layout") | never |
| `org.eclipse.elk.vertiflex` | v0.11.0 (eclipse-elk/elk#960) | only in elkjs 0.11.0 |

`knownLayoutAlgorithms()` of elkjs 0.12.2 returns 12 algorithms (`box`, `disco`, `fixed`, `force`,
`layered`, `mrtree`, `radial`, `random`, `rectpacking`, `sporeCompaction`, `sporeOverlap`,
`stress`). A graph with `elk.algorithm: topdownpacking` or `vertiflex` fails. No README entry,
changelog entry or commit message says that the two algorithms are left out on purpose.

DisCo, which elkjs left out from 0.10.0 because of #291, is back since elkjs 0.12.1 (#379); the
control case below lays out with `disco` in elkjs 0.12.2.

## Steps to reproduce

Lay out this graph with `new ELK().layout(graph)` of elkjs 0.12.2 (or paste it into the JSON editor
of elk-live). For Java: import it with `ElkGraphJson.forGraph(json).toElk()` and run
`RecursiveGraphLayoutEngine` with the meta data providers of all algorithms registered.

```json
{
  "id": "root",
  "layoutOptions": { "elk.algorithm": "topdownpacking" },
  "children": [
    { "id": "a", "width": 30, "height": 30 },
    { "id": "b", "width": 30, "height": 30 }
  ],
  "edges": [ { "id": "e", "sources": ["a"], "targets": ["b"] } ]
}
```

The case `missing-algorithms_vertiflex` is the same graph with `"elk.algorithm": "vertiflex"`, and
`missing-algorithms_disco_control` the same graph with `"elk.algorithm": "disco"`.

`(await new ELK().knownLayoutAlgorithms()).map(a => a.id)` lists the registered algorithms.

## Actual result

elkjs 0.12.2:

```
org.eclipse.elk.core.UnsupportedConfigurationException: Layout algorithm 'topdownpacking' not found for Root Node root
org.eclipse.elk.core.UnsupportedConfigurationException: Layout algorithm 'vertiflex' not found for Root Node root
```

The full ids `org.eclipse.elk.topdownpacking` and `org.eclipse.elk.vertiflex` fail in the same way.
`new ELK({ algorithms: ['vertiflex'] })` does not fail; `registerLayoutAlgorithms` ignores names it
does not know.

ELK Java 0.12.2 lays out both graphs: `topdownpacking` places `a` at (12, 12) and `b` at (182, 12)
(both resized to 150 × 106.08), `vertiflex` places `a` at (0, 0) and `b` at (0, 100).

## Expected result

elkjs offers the algorithms of the ELK version it is built from, or its README says which
algorithms it leaves out.

## Cause

- `build.gradle` copies the sources of the algorithm plugins it compiles; the list has no
  `org.eclipse.elk.alg.topdownpacking` and no `org.eclipse.elk.alg.vertiflex`:
  https://github.com/kieler/elkjs/blob/0.12.2/build.gradle#L67-L82
- `ElkJs.registerLayoutAlgorithms` registers a meta data provider only for the names it knows:
  https://github.com/kieler/elkjs/blob/0.12.2/src/java/org/eclipse/elk/js/ElkJs.java#L134-L160
- The default `algorithms` of the `ELK` constructor:
  https://github.com/kieler/elkjs/blob/0.12.2/src/js/elk-api.js#L19-L29
- History: `vertiflex` was added on the branch `releases/0.11.0` (commits 01ab269 "Added vertiflex.",
  265b60f, 85d5b0e) and is in the elkjs 0.11.0 build. These commits are not on `master`, so
  elkjs 0.11.1 and later do not have it. `topdownpacking` is not in any elkjs tag.
- The README still gives the default `algorithms` as
  `[ 'layered', 'stress', 'mrtree', 'radial', 'force', 'disco' ]`
  (https://github.com/kieler/elkjs/blob/0.12.2/README.md#L240); the default in 0.12.2 also has
  `sporeOverlap`, `sporeCompaction` and `rectpacking`.

## Possible fix

Either add the two algorithms or document that they are not included. To add them (vertiflex
compiled with GWT in elkjs 0.11.0; topdownpacking was not tried):

- `build.gradle`: add `"${elkRepo}/plugins/org.eclipse.elk.alg.topdownpacking/src"` and
  `"${elkRepo}/plugins/org.eclipse.elk.alg.vertiflex/src"` to `elkSources`.
- `ElkJs.java`: import `org.eclipse.elk.alg.topdownpacking.options.*` and
  `org.eclipse.elk.alg.vertiflex.options.*` and add

  ```java
  } else if (alg.equals("topdownpacking")) {
      SERVICE.registerLayoutMetaDataProviders(new TopdownpackingMetaDataProvider());
  } else if (alg.equals("vertiflex")) {
      SERVICE.registerLayoutMetaDataProviders(new VertiFlexMetaDataProvider());
  }
  ```
- `elk-api.js`: add `'topdownpacking'` and `'vertiflex'` to the default `algorithms`, and update the
  list in the README.

## Notes

- Searched the issues of kieler/elkjs for "topdown", "topdownpacking" and "vertiflex": no report.
- Control: `missing-algorithms_disco_control` lays out with `disco` in Java, elkjs 0.12.2 and
  elk-rs, with the same result.
- elk-rs (a Rust port of ELK 0.12.2 with an elkjs-compatible API) registers both algorithms;
  its layouts of the two graphs are those of ELK Java.
