#!/bin/sh
# Builds a classpath of unmodified ELK Java v0.12.2 (all algorithm modules, graph.json) and its
# dependencies from the local Maven cache, and prints it.
#
#     CP=$(sh tests/upstream_issues/java/build_classpath.sh [output-dir])
#
# The ELK 0.12.2 jars in ~/.m2 are the ones that the Java parity export builds, with the reference
# patches of scripts/java/patches applied (run scripts/java_model_parity_trace.sh once if they are
# missing). The script checks that their sources differ from external/elk (v0.12.2) only in the
# files of those patches, compiles the unmodified versions of these files from external/elk into
# <output-dir>/overlay and puts the overlay first on the classpath. The result behaves like
# unmodified ELK v0.12.2. Default output directory: target/upstream-issues-java.
set -eu

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
OUT=${1:-$ROOT/target/upstream-issues-java}
M2=${MAVEN_REPOSITORY:-$HOME/.m2/repository}
ELK=$ROOT/external/elk
MODULES="core graph graph.json alg.common alg.layered alg.mrtree alg.radial alg.force alg.disco alg.rectpacking alg.spore alg.topdownpacking alg.vertiflex"
BUNDLES="com.google.guava com.google.guava.failureaccess com.google.gson org.eclipse.emf.common org.eclipse.emf.ecore org.eclipse.xtext.xbase.lib"

if [ "$(git -C "$ELK" rev-parse HEAD)" != "cd287dc28adc79628ebaaee93d4e47b9e54f4622" ]; then
    echo "external/elk is not ELK v0.12.2 (cd287dc2)" >&2
    exit 1
fi

# The files that the reference patches change, relative to plugins/.
patched=$(sed -n 's|^+++ b/plugins/||p' "$ROOT"/scripts/java/patches/*.patch | sort -u)

rm -rf "$OUT" && mkdir -p "$OUT/sources" "$OUT/overlay"
classpath=""
for module in $MODULES; do
    base=$M2/org/eclipse/elk/org.eclipse.elk.$module/0.12.2/org.eclipse.elk.$module-0.12.2
    if [ ! -f "$base.jar" ] || [ ! -f "$base-sources.jar" ]; then
        echo "missing $base.jar or its sources: run the Java parity export once" >&2
        exit 1
    fi
    classpath="$classpath:$base.jar"
    mkdir -p "$OUT/sources/$module"
    (cd "$OUT/sources/$module" && unzip -q -o "$base-sources.jar")
    # Every source file of external/elk must be in the jar unchanged, except the patched ones.
    (cd "$ELK/plugins/org.eclipse.elk.$module/src" && find . -name '*.java') | while read -r file; do
        relative=org.eclipse.elk.$module/src/${file#./}
        if ! cmp -s "$ELK/plugins/$relative" "$OUT/sources/$module/$file" \
            && ! printf '%s\n' "$patched" | grep -qx "$relative"; then
            echo "$relative"
        fi
    done >> "$OUT/unexpected.txt"
done
if [ -s "$OUT/unexpected.txt" ]; then
    echo "the cached ELK jars differ from ELK v0.12.2 in files that no reference patch changes:" >&2
    cat "$OUT/unexpected.txt" >&2
    exit 1
fi
for bundle in $BUNDLES; do
    jar=$(ls "$M2"/p2/osgi/bundle/"$bundle"/*/*.jar 2>/dev/null | grep -v '\.source' | head -n 1)
    if [ -z "$jar" ]; then
        echo "missing the dependency $bundle in $M2/p2/osgi/bundle" >&2
        exit 1
    fi
    classpath="$classpath:$jar"
done
classpath=${classpath#:}

# shellcheck disable=SC2086
javac -g -nowarn -cp "$classpath" -d "$OUT/overlay" $(printf '%s\n' "$patched" | sed "s|^|$ELK/plugins/|") >&2
rm -rf "$OUT/sources" "$OUT/unexpected.txt"
printf '%s\n' "$OUT/overlay:$classpath" > "$OUT/classpath.txt"
cat "$OUT/classpath.txt"
