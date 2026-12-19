#!/bin/sh
# Guard against new process-wide editor state in crates that should move to an
# explicit Session/context instead. Run with --write-baseline to refresh the
# checked-in counts after removing/moving existing globals.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
BASELINE="$ROOT/contrib/ci/global_state_baseline.txt"

cd "$ROOT"

PATTERN='thread_local!|OnceLock|LazyLock|lazy_static!|static[[:space:]]+mut|static[[:space:]]+[A-Z_][A-Z0-9_]*[[:space:]]*:[^=]*(Mutex|RwLock|OnceCell|OnceLock)|static[[:space:]]+[A-Z_][A-Z0-9_]*[[:space:]]*:[^=]*ACTIVE'

count_file() {
    file=$1
    grep -En "$PATTERN" "$file" 2>/dev/null | awk -v f="$file" '
        {
            line = $0
            sub(/^[0-9]+:/, "", line)
            if (line ~ /^[[:space:]]*(\/\/|\/\*|\*)/) next
            n++
        }
        END { if (n > 0) printf "%d\t%s\n", n, f }
    ' || true
}

current_counts() {
    find helix-view/src helix-term/src helix-js/src -type f -name '*.rs' | sort | while IFS= read -r file; do
        count_file "$file"
    done
}

if [ "${1:-}" = "--write-baseline" ]; then
    current_counts > "$BASELINE"
    echo "wrote $BASELINE"
    exit 0
fi

if [ ! -f "$BASELINE" ]; then
    echo "missing baseline: $BASELINE (run $0 --write-baseline)" >&2
    exit 2
fi

tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
current_counts > "$tmp"

status=0
while IFS=$(printf '\t') read -r count path; do
    [ -n "$path" ] || continue
    cur=$(awk -F '\t' -v p="$path" '$2 == p { print $1 }' "$tmp")
    cur=${cur:-0}
    if [ "$cur" -gt "$count" ]; then
        echo "FAIL: new process-wide state in $path (baseline $count, current $cur)" >&2
        status=1
    fi
done < "$BASELINE"

while IFS=$(printf '\t') read -r cur path; do
    [ -n "$path" ] || continue
    if ! awk -F '\t' -v p="$path" '$2 == p { found = 1 } END { exit !found }' "$BASELINE"; then
        echo "FAIL: new file with process-wide state: $path ($cur)" >&2
        status=1
    fi
done < "$tmp"

if [ "$status" -eq 0 ]; then
    echo "ok: no new process-wide editor state"
fi
exit "$status"
