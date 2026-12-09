#!/usr/bin/env python3
"""Checks the fixtures of tests/layered_java_parity against ELK Java, or writes them again.

The classpath must hold the compiled modules of unmodified ELK v0.12.2 (core, graph,
graph.json, alg.common, alg.layered) and their dependencies (Gson, Guava, EMF, Xtext lib).

    python3 -B tests/layered_java_parity/java/check_reference.py --classpath "$ELK_REFERENCE_CLASSPATH"

Without --write, the script fails if a Java result differs from `<name>.expected.json` or
from the entry of the case in `references.json`. With --write, it writes both for every
`<name>.input.json` in the directory.

ELK Java writes a coordinate that is not finite as `NaN` or `Infinity`. The expected files have
`null` there, which is what elkjs (`JSON.stringify`) and elk-rs write.

The cases in `ZERO_SIZE_RESIZE_CASES` are the exception. Their root graph has no size, and
unmodified ELK Java divides by that size when it resizes the root graph (`ElkUtil.resizeNode`):
it writes `NaN` for the y of the root ports, and elkjs writes `null`. Their expected files hold
the result of the corrected reference (`scripts/java/patches/0002-finite-zero-size-resize.patch`),
which elk-rs follows. For these cases the check accepts a Java layout that differs from the
expected file only where Java writes a value that is not finite, and --write keeps their expected
files. See `UPSTREAM_ISSUES.md` (`resize-zero-size-nan`).
"""

import argparse
import json
import pathlib
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).resolve().parent
FIXTURES = HERE.parent
JAVA_VERSION = "unmodified ELK v0.12.2"
ZERO_SIZE_RESIZE_CASES = {
    "root_port_edge",
    "root_port_edge_down",
    "root_port_edge_include_children",
    "root_port_edge_reversed",
    "root_ports_without_edges_east_and_north",
    "root_ports_without_edges_fixed_side",
    "root_ports_without_edges_fixed_side_include_children",
}


def differences(java, expected, path=""):
    """The paths where two layouts differ, with the two values; None for a different structure."""
    if isinstance(java, dict) and isinstance(expected, dict):
        if set(java) != set(expected):
            return None
        found = []
        for key in java:
            inner = differences(java[key], expected[key], f"{path}.{key}" if path else key)
            if inner is None:
                return None
            found += inner
        return found
    if isinstance(java, list) and isinstance(expected, list):
        if len(java) != len(expected):
            return None
        found = []
        for index, (left, right) in enumerate(zip(java, expected)):
            inner = differences(left, right, f"{path}[{index}]")
            if inner is None:
                return None
            found += inner
        return found
    return [] if java == expected else [(path, java, expected)]


def only_zero_size_resize(java, expected):
    """Whether Java differs from the corrected reference only by values that are not finite."""
    found = differences(java, expected)
    return bool(found) and all(left is None and isinstance(right, (int, float)) for _, left, right in found)


def java_results(classpath, inputs):
    with tempfile.TemporaryDirectory() as classes:
        subprocess.run(
            ["javac", "-cp", classpath, "-d", classes, str(HERE / "LayoutProbe.java")],
            check=True,
        )
        output = subprocess.run(
            ["java", "-cp", f"{classpath}:{classes}", "LayoutProbe", *map(str, inputs)],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    results = {}
    current = None
    for line in output.splitlines():
        if line.startswith("== "):
            current = line[3:]
        elif current is not None and current not in results and line.strip():
            results[current] = line
    return results


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--classpath", required=True)
    parser.add_argument("--write", action="store_true")
    arguments = parser.parse_args()

    inputs = sorted(FIXTURES.glob("*.input.json"))
    results = java_results(arguments.classpath, inputs)
    reference_path = FIXTURES / "references.json"
    recorded = {} if arguments.write else json.loads(reference_path.read_text())["results"]
    references = {}
    failures = []

    for path in inputs:
        name = path.name[: -len(".input.json")]
        line = results.get(str(path))
        expected_path = FIXTURES / f"{name}.expected.json"
        if line is None:
            failures.append(f"{name}: no result from ELK Java")
        elif line.startswith("ERROR "):
            references[name] = line[len("ERROR "):].strip()
            if arguments.write:
                expected_path.unlink(missing_ok=True)
            elif recorded.get(name) != references[name]:
                failures.append(f"{name}: ELK Java reports {references[name]!r}, recorded {recorded.get(name)!r}")
        else:
            references[name] = "layout"
            layout = json.loads(line, parse_constant=lambda _constant: None)
            corrected = name in ZERO_SIZE_RESIZE_CASES
            if arguments.write:
                if not corrected:
                    write_json(expected_path, layout)
            elif recorded.get(name) != "layout":
                failures.append(f"{name}: ELK Java lays the graph out, recorded {recorded.get(name)!r}")
            elif corrected:
                expected = json.loads(expected_path.read_text())
                if expected == layout:
                    failures.append(f"{name}: ELK Java now writes the corrected layout; remove the case "
                                    "from ZERO_SIZE_RESIZE_CASES")
                elif not only_zero_size_resize(layout, expected):
                    failures.append(f"{name}: the layout of ELK Java differs from {expected_path.name} "
                                    "in more than the values that are not finite")
            elif json.loads(expected_path.read_text()) != layout:
                failures.append(f"{name}: the layout of ELK Java differs from {expected_path.name}")

    if arguments.write:
        write_json(reference_path, {"java": JAVA_VERSION, "results": references})
    elif set(recorded) != set(references):
        failures.append("references.json lists other cases than the input files")

    for failure in failures:
        print(failure, file=sys.stderr)
    layouts = sum(1 for result in references.values() if result == "layout")
    print(f"{len(references)} cases: {layouts} layouts, {len(references) - layouts} exceptions, {len(failures)} failures")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
