#!/usr/bin/env bash
# CI helper: runs a command and, if it fails, repeats the useful part of the output as
# GitHub error annotations (readable without access to the job log).
# Usage: scripts/macos/ci-run.sh "<label>" command [args...]
set -uo pipefail

label="$1"
shift
log="$(mktemp "${TMPDIR:-/tmp}/nightgit-ci.XXXXXX")"

"$@" 2>&1 | tee "$log"
status=${PIPESTATUS[0]}

if [ "$status" != 0 ]; then
    awk -v label="$label" -v status="$status" '
        function enc(s) {
            gsub(/%/, "%25", s)
            gsub(/\r/, "", s)
            gsub(/\n/, "%0A", s)
            return s
        }
        function emit(title, body) {
            if (count >= 9 || (title SUBSEP body) in seen) return
            seen[title, body] = 1
            count++
            gsub(/[:,%]/, " ", title)
            printf "::error title=%s::%s\n", title, enc(substr(body, 1, 3500))
        }
        function flush() {
            if (kind == "compile") emit(label " compile error", block)
            if (kind == "test") emit(label " " name, block)
            kind = ""; block = ""; lines = 0
        }
        function add(s) {
            if (lines < 40) { block = block (lines ? "\n" : "") substr(s, 1, 300); lines++ }
        }
        {
            gsub(/\033\[[0-9;]*m/, "")
            total++
            tail[total % 40] = substr($0, 1, 300)
        }
        /^test .* \.\.\. FAILED/ { failed = failed "\n" $2 }
        /^---- .* ----/ { flush(); kind = "test"; name = $2; add($0); next }
        /^(failures:|test result:)/ { flush(); next }
        /^error(\[E[0-9]+\])?:/ || /^error(\[E[0-9]+\])/ {
            flush()
            if ($0 ~ /^error: (could not compile|aborting due to|test failed|[0-9]+ targets? failed)/) next
            kind = "compile"; add($0); next
        }
        kind == "compile" && /^$/ { flush(); next }
        kind == "compile" && /^(warning|   Compiling|    Finished)/ { flush(); next }
        kind != "" { add($0) }
        END {
            flush()
            if (failed != "") emit(label " failing tests", substr(failed, 2))
            all = ""
            first = total > 39 ? total - 38 : 1
            for (i = first; i <= total; i++) all = all (i > first ? "\n" : "") tail[i % 40]
            # Always include the end of the log: linker and script errors end up there.
            count = count > 9 ? 9 : count
            printf "::error title=%s failed (exit %s), end of log::%s\n", label, status, enc(all)
        }
    ' "$log"
fi

rm -f "$log"
exit "$status"
