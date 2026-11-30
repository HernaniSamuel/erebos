#!/bin/sh
# The quality gate of AGENTS.md, as one command. It checks formatting
# instead of applying it, so running it never changes the tree.
#
# With no argument it prints everything. The other two modes are for coding
# agents, which pay for every line they read and for every call:
#
#   --quiet  prints one line per gate and, for a gate that fails, only the
#            lines that name what failed. The whole output is in target/check/.
#   --wait   waits for a --quiet run that the agent's tool moved to the
#            background, and prints its summary. It gives up after 170 s,
#            before a tool that does that after 180 s moves it too.
cd "$(dirname "$0")/.." || exit 1
dir=target/check

case "${1:-}" in
'')
    set -e
    cargo fmt --all --check
    cargo clippy --all-targets -- -D warnings
    cargo test
    ;;
--quiet)
    mkdir -p "$dir" || exit 1
    rm -f "$dir/status"
    : >"$dir/summary"
    say() { printf '%s\n' "$*" | tee -a "$dir/summary"; }
    finish() {
        say "GATES EXIT $1"
        echo "$1" >"$dir/status"
        exit "$1"
    }
    gate() {
        name=$1
        shift
        "$@" >"$dir/$name.log" 2>&1
        code=$?
        if [ "$code" -eq 0 ]; then
            say "$name: ok"
            return
        fi
        say "$name: FAILED (the whole output: $dir/$name.log)"
        {
            grep -E '^(error|warning|Diff in|test .* FAILED|---- |thread .* panicked|test result: FAILED)' \
                "$dir/$name.log" | head -n 40
            echo '[last lines]'
            tail -n 25 "$dir/$name.log"
        } | tee -a "$dir/summary"
        finish "$code"
    }
    gate fmt cargo fmt --all --check
    gate clippy cargo clippy --all-targets -- -D warnings
    gate test cargo test
    say "$(awk '/^test result: ok/ { n += $4 } END { print "tests passed: " n + 0 }' "$dir/test.log")"
    finish 0
    ;;
--wait)
    waited=0
    while [ ! -f "$dir/status" ]; do
        if [ "$waited" -ge 170 ]; then
            echo "still running: run 'sh scripts/check.sh --wait' again."
            echo "If no cargo process is running, the run died: start it again."
            exit 3
        fi
        sleep 5
        waited=$((waited + 5))
    done
    cat "$dir/summary"
    exit "$(cat "$dir/status")"
    ;;
*)
    echo "usage: sh scripts/check.sh [--quiet | --wait]" >&2
    exit 2
    ;;
esac
