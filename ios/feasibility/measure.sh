#!/usr/bin/env bash
# Measures startup, memory and CPU in an iPhone simulator, then prints a results table.
# See README.md for the method.
#
#   measure.sh <results.csv> [repeats]    Run the measurements and write them to a new file.
#   measure.sh --summary <results.csv>    Print the table for an existing file.
#
# Set DEVICE to the name of another simulator. The default is "iPhone 17".
set -euo pipefail

APP="io.github.kashmithnisakya.habitat.feasibility"
# Set MODES to measure only some of them. Keep each CompileAgain mode after its CompileFirst mode.
MODES="${MODES:-CraneliftOnDevice CraneliftPrecompiled PulleyOnDevice PulleyPrecompiled CraneliftCompileFirst CraneliftCompileAgain PulleyCompileFirst PulleyCompileAgain}"
GUESTS="Hello Large"
HEADER="mode,guest,file_kb,app_ms,cold_us,warm_us,base_kb,peak_kb,cpu_elapsed_us,cpu_time_us,wait_elapsed_us,wait_time_us"
DEVICE="${DEVICE:-iPhone 17}"
TIMEOUT_SECONDS=300

HERE="$(cd "$(dirname "$0")" && pwd)"

# Prints a Markdown table with the median of each measurement, and the range of the cold start.
summarize() {
    grep -v -E '^(#|mode,)' "$1" | awk -F, '
        function median(key, column,    i, j, value, count, sorted) {
            count = runs[key]
            for (i = 1; i <= count; i++) {
                value = data[key, column, i]
                for (j = i - 1; j >= 1 && sorted[j] > value; j--) sorted[j + 1] = sorted[j]
                sorted[j + 1] = value
            }
            low = sorted[1]
            high = sorted[count]
            return count % 2 ? sorted[(count + 1) / 2] : (sorted[count / 2] + sorted[count / 2 + 1]) / 2
        }
        {
            key = $1 " | " $2
            if (!(key in runs)) order[++keys] = key
            n = ++runs[key]
            data[key, "app", n] = $4
            data[key, "cold", n] = $5 / 1000
            data[key, "warm", n] = $6
            data[key, "base", n] = $7 / 1024
            data[key, "added", n] = ($8 - $7) / 1024
            data[key, "cpu", n] = $10 / 1000
            data[key, "elapsed", n] = $9 / 1000
            data[key, "wait", n] = $12 / 1000
            file[key] = $3
        }
        END {
            print "| Mode | Guest | File (KB) | Runs | App start (ms) | Agent cold start, median (range) (ms) | Warm start (us) | Memory before agent (MB) | Memory added (MB) | CPU workload, CPU time (ms) | CPU workload, elapsed (ms) | CPU time while waiting (ms) |"
            print "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"
            for (k = 1; k <= keys; k++) {
                key = order[k]
                cold = median(key, "cold")
                coldLow = low
                coldHigh = high
                printf "| %s | %d | %d | %.0f | %.1f (%.1f-%.1f) | %.0f | %.0f | %.1f | %.0f | %.0f | %.1f |\n", key, file[key], runs[key], median(key, "app"), cold, coldLow, coldHigh, median(key, "warm"), median(key, "base"), median(key, "added"), median(key, "cpu"), median(key, "elapsed"), median(key, "wait")
            }
        }'
}

if [ "${1:-}" = "--summary" ]; then
    summarize "$2"
    exit 0
fi

OUTPUT="${1:?Usage: measure.sh <results.csv> [repeats]}"
REPEATS="${2:-15}"
if [ -e "$OUTPUT" ]; then
    echo "$OUTPUT already exists." >&2
    exit 1
fi

BUNDLE="$HERE/build/simulator/HabitatFeasibility.app"
[ -d "$BUNDLE" ] || { echo "Missing $BUNDLE. Run build.sh first." >&2; exit 1; }

UDID="$(xcrun simctl list devices available | grep -F "$DEVICE (" | head -1 | sed -E 's/.*\(([0-9A-F-]{36})\).*/\1/')"
[ -n "$UDID" ] || { echo "No simulator called $DEVICE. See: xcrun simctl list devices available" >&2; exit 1; }

# Starts one measurement in a new process and prints its row without the MEASURE prefix.
run_once() {
    local mode="$1" guest="$2" output line="" waited=0 pid
    output="$(mktemp)"
    # This returns when the app exits, which the app does once it has printed its row.
    xcrun simctl launch --console --terminate-running-process "$UDID" "$APP" measure "$mode" "$guest" >"$output" 2>&1 &
    pid=$!
    while kill -0 "$pid" 2>/dev/null; do
        sleep 0.2
        waited=$((waited + 1))
        if [ "$waited" -gt $((TIMEOUT_SECONDS * 5)) ]; then
            xcrun simctl terminate "$UDID" "$APP" >/dev/null 2>&1 || true
            rm -f "$output"
            echo "Timed out: $mode $guest" >&2
            return 1
        fi
    done
    line="$(tr -d '\r' < "$output" | grep -E '^(MEASURE|FAIL)' | head -1 || true)"
    rm -f "$output"
    case "$line" in
        MEASURE,*) echo "${line#MEASURE,}" ;;
        *) echo "${line:-No result: $mode $guest}" >&2; return 1 ;;
    esac
}

echo "==> Starting $DEVICE"
xcrun simctl bootstatus "$UDID" -b >/dev/null
# A fresh install, so that no files are left from an earlier build.
xcrun simctl uninstall "$UDID" "$APP" >/dev/null 2>&1 || true
xcrun simctl install "$UDID" "$BUNDLE"

{
    echo "# device: $DEVICE simulator, $(xcrun simctl getenv "$UDID" SIMULATOR_MODEL_IDENTIFIER)"
    echo "# ios: $(xcrun simctl getenv "$UDID" SIMULATOR_RUNTIME_VERSION)"
    echo "# simulator: 1"
    echo "# host: $(sysctl -n hw.model), $(sysctl -n machdep.cpu.brand_string), $(sysctl -n hw.ncpu) cores"
    echo "# host memory: $(($(sysctl -n hw.memsize) / 1024 / 1024)) MB"
    echo "# host os: macOS $(sw_vers -productVersion)"
    echo "# page size: $(sysctl -n hw.pagesize)"
    echo "# repeats: $REPEATS"
    echo "$HEADER"
} > "$OUTPUT"

# The first launch extracts the guest files, which would distort its memory figure.
echo "==> Extracting guest files"
run_once PulleyPrecompiled Hello >/dev/null

# Each repeat runs every combination, so slow drift affects them all equally.
for repeat in $(seq 1 "$REPEATS"); do
    echo "==> Repeat $repeat of $REPEATS"
    for guest in $GUESTS; do
        for mode in $MODES; do
            run_once "$mode" "$guest" >> "$OUTPUT"
        done
    done
done

summarize "$OUTPUT"
