#!/usr/bin/env bash
# Runs macos-blackhole.sh N times on a hosted macOS runner without stopping at a failure,
# to see how often the runner overloads and what each step reports when it does. Each
# iteration's logs go to <log dir>/iter-NN; one SUMMARY line each, then the loop's ODD lines
# and the script's verdict lines. AC2_BLACKHOLE_JUDGE passes through (strict by default).
# The microphone-grant revocation at the end of macos-blackhole.sh is skipped every time, so
# later iterations can still capture.
#
#   tools/release/macos-blackhole-loop.sh target/debug virtual-audio-logs target/debug/coreaudio-loop [N]
set -uo pipefail
BIN=$1 LOG=$2 LOOP=$3 N=${4:-20}
mkdir -p "$LOG"
export AC2_BLACKHOLE_SKIP_REVOKE=1
fails=0
for i in $(seq -w 1 "$N"); do
    d="$LOG/iter-$i"
    mkdir -p "$d"
    start=$(date +%s)
    AC2_BLACKHOLE_KEEP="$d/kept" tools/release/macos-blackhole.sh "$BIN" "$d" "$LOOP" > "$d/script.txt" 2>&1
    rc=$?
    ((rc == 0)) || fails=$((fails + 1))
    st=$(jq -c '.capture | {xruns: .xrun_blocks, gaps: .index_gaps, disc: .discontinuity_blocks}' \
        "$d/coreaudio-selftest-duplex.json" 2> /dev/null)
    fr=$(jq -r .frames "$d/coreaudio-rec-stop.json" 2> /dev/null)
    di=$(jq -r .discontinuities "$d/coreaudio-rec-stop.json" 2> /dev/null)
    res=$(grep '^RESULT' "$d/coreaudio-loop.txt" 2> /dev/null | tr '\n' '|')
    ev=$(grep -c '^reported runner event' "$d/script.txt")
    echo "SUMMARY iter=$i rc=$rc secs=$(($(date +%s) - start)) selftest=$st session_frames=$fr session_disc=$di runner_events=$ev loop=$res"
    grep -h '^ODD' "$d/coreaudio-loop.txt" 2> /dev/null
    grep -hE '^(FAIL|reported runner event)' "$d/script.txt" 2> /dev/null | sed "s/^/  iter $i /"
done
echo "TOTAL $fails of $N iterations failed"
