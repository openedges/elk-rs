#!/usr/bin/env python3
"""Runs the reproductions of the upstream issue drafts on ELK Java, elkjs and elk-rs and checks the results.

Every case of `cases.json` names a graph in `repro/` and the result that the issue draft reports
for unmodified ELK Java, for elkjs and for elk-rs. The script lays the graph out in a new JVM or
Node process for every run, so that a layout that does not finish can be stopped, and fails if a
result differs from the one in `cases.json`. (A new JVM with default flags repeats the same identity
hash codes; cases that depend on them pass `-XX:hashCode=0` in `jvm_args`.)

    python3 -B tests/upstream_issues/verify.py --classpath "$ELK_UNMODIFIED_CLASSPATH"
    python3 -B tests/upstream_issues/verify.py --classpath "$CP" --only tarjan-integer-identity-chain-129
    python3 -B tests/upstream_issues/verify.py --classpath "$CP" --write-results

The classpath must hold unmodified ELK v0.12.2 (all algorithm modules, graph.json) and its
dependencies; `UPSTREAM_ISSUES.md` says how to build one. elkjs is the `elkjs` devDependency of
plugins/org.eclipse.elk.js, and elk-rs is the local package there with the native addon that
`sh build.sh` builds. --engine runs one engine; a check that compares with ELK Java still runs
Java and needs --classpath. With --write-results the observed results go to `results.json`; a
run with --only or --engine replaces only its own results.

Expected results (`"java"`, `"elkjs"` and `"elk-rs"` of a case; a missing engine is not run):

- `{"expect": "layout"}`: the layout succeeds and has no NaN or Infinity (elkjs: `null`).
- `{"expect": "error", "match": "...", "at": "..."}`: the layout fails; `match` is part of the
  error line (`<class>: <message>` for Java, the message for elkjs and elk-rs), `at` part of the first
  stack frame of ELK (Java only).
- `{"expect": "timeout", "timeout": 30}`: the layout has not finished after `timeout` seconds.
- `{"expect": "no_result", "timeout": 30}`: the process ends without a result line (for example
  Node.js out of memory) or has not finished after `timeout` seconds; which of the two comes first
  depends on the load of the machine.
- `{"expect": "nonfinite", "paths": ["ports[0].y"]}`: the layout succeeds and writes NaN or
  Infinity (elkjs: `null`) at each path, or anywhere if `paths` is missing.
- `{"expect": "varies", "runs": 8}`: every run succeeds and not all runs give the same output
  (ignoring `layoutOptions` and `$H`); `{"expect": "stable", "runs": 8}`: every run succeeds
  and gives the same output.
- `{"expect": "differs", "other": "<case>"}` and `{"expect": "same", "other": "<case>"}`: the
  output differs from, or equals, the output of the other case on the same engine, ignoring
  `layoutOptions` (and the `$H` hash codes of elkjs).

A spec whose layout succeeds can also check:

- `"values": {"children[b].x": 62.1, "width": null}`: the value at each path (an index or the
  `id` of an element in brackets) is the number within `"tolerance"` (default 1e-9), or NaN or
  Infinity for `null`.
- `"engines": {"java": "same"}` or `{"java": "differs"}`: the output equals, or differs from,
  the output of another engine for the same case.

`"jvm_args"` of the Java side are passed to the JVM (for example `["-ea"]`).
"""

import argparse
import concurrent.futures
import datetime
import json
import math
import pathlib
import re
import subprocess
import sys
import tempfile
import threading

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent.parent
DEFAULT_TIMEOUT = 30
DEFAULT_RUNS = 8
ENGINES = ("java", "elkjs", "elk-rs")


class Run:
    """The result of one layout: `layout` (parsed graph), `error` (line, frame) or `timeout`."""

    def __init__(self, kind, graph=None, text=None, error=None, frame=None):
        self.kind = kind
        self.graph = graph
        self.text = text
        self.error = error
        self.frame = frame


def parse_output(stdout: str) -> "Run":
    lines = stdout.splitlines()
    layout = next((line for line in lines if line.startswith("LAYOUT ")), None)
    if layout is not None:
        text = layout[len("LAYOUT "):]
        # ELK Java writes NaN and Infinity; elkjs writes null. Both become None.
        graph = json.loads(text, parse_constant=lambda _constant: None)
        return Run("layout", graph=graph, text=text)
    error = next((line[len("ERROR "):] for line in lines if line.startswith("ERROR ")), None)
    frame = next((line[len("AT "):] for line in lines if line.startswith("AT ")), None)
    if error is not None:
        return Run("error", error=error, frame=frame)
    return Run("error", error="no result: " + (stdout.strip()[-300:] or "empty output"))


def run_engine(command, timeout):
    try:
        completed = subprocess.run(command, capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return Run("timeout")
    run = parse_output(completed.stdout)
    if run.kind == "error" and run.error is not None and run.error.startswith("no result"):
        # The process ended without a result line (for example Node.js out of memory): keep the
        # line of stderr that says why, not the native stack trace.
        lines = [line.strip() for line in completed.stderr.splitlines() if line.strip()]
        reason = next((line for line in lines if "FATAL" in line or "Error" in line), lines[0] if lines else "")
        run.error = f"{run.error} ({reason[:200]})"
    return run


def nonfinite_paths(value, path=""):
    if value is None:
        return [path]
    if isinstance(value, dict):
        return [p for key, item in value.items() if key not in IGNORED_KEYS
                for p in nonfinite_paths(item, f"{path}.{key}" if path else key)]
    if isinstance(value, list):
        return [p for index, item in enumerate(value) for p in nonfinite_paths(item, f"{path}[{index}]")]
    return []


IGNORED_KEYS = ("layoutOptions", "$H")  # `$H` is a GWT identity hash code that elkjs writes


def without_options(value):
    if isinstance(value, dict):
        return {key: without_options(item) for key, item in value.items() if key not in IGNORED_KEYS}
    if isinstance(value, list):
        return [without_options(item) for item in value]
    return value


def canonical(graph):
    return json.dumps(without_options(graph), sort_keys=True)


def value_at(graph, path):
    """The value at `path`, for example `children[b].ports[0].y` (an index or the `id` of an element)."""
    value = graph
    for name, index in re.findall(r"([^.\[\]]+)|\[([^\]]*)\]", path):
        if name:
            value = value[name]
        elif index.isdigit():
            value = value[int(index)]
        else:
            value = next(item for item in value if item.get("id") == index)
    return value


def value_problems(graph, spec):
    tolerance = spec.get("tolerance", 1e-9)
    problems = []
    for path, wanted in spec.get("values", {}).items():
        try:
            actual = value_at(graph, path)
        except (KeyError, IndexError, StopIteration, TypeError):
            problems.append(f"{path} is missing")
            continue
        if wanted is None:
            matches = actual is None or (isinstance(actual, float) and not math.isfinite(actual))
        elif isinstance(wanted, (int, float)) and isinstance(actual, (int, float)):
            matches = abs(actual - wanted) <= tolerance
        else:
            matches = actual == wanted
        if not matches:
            problems.append(f"{path} = {actual}, not {wanted}")
    return problems


def describe(run):
    if run.kind == "timeout":
        return "no result before the timeout"
    if run.kind == "error":
        return (run.error or "") + (f" (at {run.frame})" if run.frame else "")
    bad = nonfinite_paths(run.graph)
    return "layout" + (f" with NaN/Infinity at {', '.join(bad[:6])}" if bad else "")


class Verifier:
    def __init__(self, cases, classpath, probe_classes, jobs):
        self.cases = cases
        self.classpath = classpath
        self.probe_classes = probe_classes
        self.jobs = jobs
        self.cache = {}
        self.locks = {}
        self.locks_lock = threading.Lock()

    def command(self, engine, case_name, spec):
        graph = str(HERE / self.cases[case_name]["input"])
        if engine == "java":
            classpath = f"{self.probe_classes}:{self.classpath}"
            return ["java", *spec.get("jvm_args", []), "-Xmx2g", "-cp", classpath, "UpstreamProbe", graph]
        return ["node", str(HERE / "js_probe.cjs"), engine, graph]

    def first_run(self, engine, case_name):
        key = (engine, case_name)
        with self.locks_lock:
            lock = self.locks.setdefault(key, threading.Lock())
        with lock:
            if key not in self.cache:
                spec = self.cases[case_name].get(engine, {})
                self.cache[key] = run_engine(self.command(engine, case_name, spec),
                                             spec.get("timeout", DEFAULT_TIMEOUT))
        return self.cache[key]

    def check(self, engine, case_name):
        ok, observed = self.check_expectation(engine, case_name)
        spec = self.cases[case_name][engine]
        run = self.first_run(engine, case_name)
        if not ok or run.kind != "layout":
            return ok, observed
        problems = value_problems(run.graph, spec)
        if spec.get("values") and not problems:
            observed += f"; {len(spec['values'])} values as expected"
        for other_engine, relation in spec.get("engines", {}).items():
            other = self.first_run(other_engine, case_name)
            if other.kind != "layout":
                problems.append(f"{other_engine}: {describe(other)}")
                continue
            equal = without_options(run.graph) == without_options(other.graph)
            observed += f"; {'equal to' if equal else 'different from'} {other_engine}"
            if equal != (relation == "same"):
                problems.append(f"expected {relation} as {other_engine}")
        if problems:
            return False, observed + "; " + "; ".join(problems)
        return True, observed

    def check_expectation(self, engine, case_name):
        spec = self.cases[case_name][engine]
        expect = spec["expect"]
        run = self.first_run(engine, case_name)
        observed = describe(run)
        if expect == "timeout":
            return run.kind == "timeout", observed
        if expect == "no_result":
            no_result = run.kind == "error" and (run.error or "").startswith("no result")
            return run.kind == "timeout" or no_result, observed
        if expect == "error":
            ok = (run.kind == "error" and spec.get("match", "") in (run.error or "")
                  and spec.get("at", "") in (run.frame or ""))
            return ok, observed
        if run.kind != "layout":
            return False, observed
        if expect == "layout":
            return not nonfinite_paths(run.graph), observed
        if expect == "nonfinite":
            bad = set(nonfinite_paths(run.graph))
            wanted = spec.get("paths")
            return (all(path in bad for path in wanted) if wanted else bool(bad)), observed
        if expect in ("varies", "stable"):
            runs = spec.get("runs", DEFAULT_RUNS)
            outputs = {canonical(run.graph)}
            failures = []
            for _ in range(runs - 1):
                other = run_engine(self.command(engine, case_name, spec), spec.get("timeout", DEFAULT_TIMEOUT))
                if other.kind != "layout":
                    failures.append(describe(other))
                else:
                    outputs.add(canonical(other.graph))
            observed = f"{len(outputs)} different outputs in {runs} runs" + (
                f"; failed runs: {failures[:2]}" if failures else "")
            return (len(outputs) > 1) == (expect == "varies") and not failures, observed
        if expect in ("differs", "same"):
            other = self.first_run(engine, spec["other"])
            if other.kind != "layout":
                return False, f"{observed}; {spec['other']}: {describe(other)}"
            equal = without_options(run.graph) == without_options(other.graph)
            observed = f"layout {'equal to' if equal else 'different from'} {spec['other']}"
            return equal == (expect == "same"), observed
        raise ValueError(f"{case_name}: unknown expectation {expect!r}")


def compile_probe(classpath, directory):
    subprocess.run(["javac", "-nowarn", "-cp", classpath, "-d", directory,
                    str(HERE / "java" / "UpstreamProbe.java")], check=True)


def main():
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--classpath", help="unmodified ELK v0.12.2 and its dependencies")
    parser.add_argument("--cases", default=str(HERE / "cases.json"), help="the case manifest")
    parser.add_argument("--only", nargs="+", help="names of the cases to run")
    parser.add_argument("--engine", choices=ENGINES, help="run only one engine")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--write-results", action="store_true")
    arguments = parser.parse_args()

    manifest = json.loads(pathlib.Path(arguments.cases).read_text())
    cases = manifest["cases"]
    names = arguments.only or sorted(cases)
    unknown = [name for name in names if name not in cases]
    if unknown:
        parser.error(f"unknown cases: {', '.join(unknown)}")
    engines = [arguments.engine] if arguments.engine else list(ENGINES)
    # A check of one engine can compare with ELK Java ("engines": {"java": ...}).
    needs_java = "java" in engines or any(
        "java" in cases[name][engine].get("engines", {})
        for name in names for engine in engines if engine in cases[name])
    if needs_java and not arguments.classpath:
        parser.error("--classpath is required to run ELK Java (also for a check that compares with it)")

    problems = []
    for name in names:
        case = cases[name]
        for draft in case.get("issues", []):
            if not (HERE / draft).is_file():
                problems.append(f"{name}: the issue draft {draft} does not exist")
        if not (HERE / case["input"]).is_file():
            problems.append(f"{name}: the input {case['input']} does not exist")

    with tempfile.TemporaryDirectory() as probe_classes:
        if needs_java:
            compile_probe(arguments.classpath, probe_classes)
        verifier = Verifier(cases, arguments.classpath, probe_classes, arguments.jobs)
        tasks = [(engine, name) for name in names for engine in engines if engine in cases[name]]
        results = {}
        with concurrent.futures.ThreadPoolExecutor(max_workers=arguments.jobs) as pool:
            futures = {pool.submit(verifier.check, engine, name): (engine, name) for engine, name in tasks}
            for future in concurrent.futures.as_completed(futures):
                engine, name = futures[future]
                ok, observed = future.result()
                results.setdefault(name, {})[engine] = {"expected": cases[name][engine]["expect"],
                                                        "observed": observed, "ok": ok}
                print(f"{'ok  ' if ok else 'FAIL'} {name} [{engine}]: {observed}", flush=True)
                if not ok:
                    problems.append(f"{name} [{engine}]: expected {cases[name][engine]}, observed {observed}")

    if arguments.write_results:
        previous = {}
        results_path = HERE / "results.json"
        # A run of some cases or of one engine keeps the other results.
        if results_path.is_file() and (arguments.only or arguments.engine):
            previous = json.loads(results_path.read_text()).get("cases", {})
        for name, entry in results.items():
            previous.setdefault(name, {}).update(entry)
        document = {
            "date": datetime.date.today().isoformat(),
            "java": manifest["java"],
            "elkjs": manifest["elkjs"],
            # The engines in the order of ENGINES, not in the order the checks finished.
            "cases": {name: {engine: entry[engine] for engine in ENGINES if engine in entry}
                      for name, entry in sorted(previous.items())},
        }
        results_path.write_text(json.dumps(document, indent=2) + "\n")

    for problem in problems:
        print(problem, file=sys.stderr)
    checked = sum(len(entry) for entry in results.values())
    print(f"{len(names)} cases, {checked} checks, {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
