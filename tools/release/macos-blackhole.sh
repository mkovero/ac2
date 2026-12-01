#!/usr/bin/env bash
# Runs the macOS binaries on the BlackHole 2ch virtual loopback driver, on the platform's
# default backend (coreaudio, the HAL directly; ac2d is started without --backend, so the
# check fails if the default is anything else): the device is listed, an in-process duplex
# self-test, and a daemon session recorded for a while with the delay finder running on it.
# Given the coreaudio-loop binary, it then checks the
# coreaudio backend's exact index with impulses (the one emitting step, see below) and, last,
# what a revoked microphone grant does. CI installs BlackHole and sox and restarts coreaudiod
# first; docs/design/macos-ci-audio.md and docs/design/coreaudio.md have the findings.
#
#   tools/release/macos-blackhole.sh target/debug virtual-audio-logs [coreaudio-loop binary]
#
# ac2 never emits: nothing here passes --emit or starts ac2's generator. coreaudio-loop
# plays -20 dBFS impulses into BlackHole under the same guards as sox. A capture check needs
# non-zero samples, so sox plays the stimulus into BlackHole: a -40 dBFS sine during the
# self-test, and during the session a stereo file rendered here (pink noise with a fixed
# seed, the second channel the first 480 samples late, circularly so the file loops without
# a seam), which the delay finder must read back. A wrong delay keeps the session's
# recording and the stimulus in the keep directory. sox plays only on a GitHub-hosted runner
# (no audio hardware) and only to a device named BlackHole.
#
# Judging (AC2_BLACKHOLE_JUDGE):
#   strict (default)  any xrun, gap or discontinuity fails.
#   lenient           for a shared hosted runner, whose VM can starve the HAL's I/O thread:
#                     an overload the backend flagged (XRUN | DISCONTINUITY) is printed as a
#                     "reported runner event" and does not fail, as long as every other check
#                     still holds outside the flagged blocks. More than 2 such events in the
#                     run fail as "runner too loaded to judge". A gap without the backend's
#                     flag, an overflow, a configuration change or a stopped stream always fails.
#
# Without the microphone grant a Core Audio capture blocks on a consent prompt nobody can
# answer instead of returning silence, so every ac2 call runs under a deadline.
set -uo pipefail

BIN=${1:?usage: macos-blackhole.sh <bin dir> <log dir>}
LOG=${2:?usage: macos-blackhole.sh <bin dir> <log dir>}
LOOP=${3:-}
DEV=${AC2_BLACKHOLE_DEVICE:-BlackHole 2ch}
SECONDS_REC=${AC2_BLACKHOLE_SECONDS:-30}
# 1024 frames lost whole cycles on the shared VM (Intel) and 512 on both architectures;
# a CI check must not flake on VM scheduling.
BUFFER=2048
DELAY=480
JUDGE=${AC2_BLACKHOLE_JUDGE:-strict}
MAX_EVENTS=2

mkdir -p "$LOG"
LOG=$(cd "$LOG" && pwd)
AC2=$(cd "$BIN" && pwd)/ac2
AC2D=$(cd "$BIN" && pwd)/ac2d
WORK=$(mktemp -d)
KEEP=${AC2_BLACKHOLE_KEEP:-$LOG/kept}
STIM=""
DAEMON=""
PINK=""

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

[[ "$JUDGE" == strict || "$JUDGE" == lenient ]] || fail "AC2_BLACKHOLE_JUDGE=$JUDGE: expected strict or lenient"

# Flagged HAL overloads seen in lenient mode, one line each.
events=()
EVENT_COUNT=0
runner_event() {
    local n=$1
    shift
    EVENT_COUNT=$((EVENT_COUNT + n))
    events+=("$*")
}

# A command with a deadline; perl because macOS has no timeout(1). Exit 142 is the alarm.
tmo() {
    local s=$1
    shift
    perl -e 'alarm shift; exec @ARGV or die "exec $ARGV[0]: $!"' "$s" "$@"
}

stimulus_start() {
    if [[ "${GITHUB_ACTIONS:-}" != true || "${RUNNER_ENVIRONMENT:-}" != github-hosted ]]; then
        fail "the sox stimulus plays only on a GitHub-hosted runner"
    fi
    [[ "$DEV" == BlackHole* ]] || fail "the sox stimulus plays only into BlackHole, not '$DEV'"
    if [[ $1 == pink ]]; then
        # 180 passes of the 20 s file: an hour, as long as the sine.
        sox -q -V1 "$PINK" -t coreaudio "$DEV" repeat 179 2> "$LOG/sox-$1.stderr.txt" &
    else
        sox -q -V1 -n -t coreaudio "$DEV" synth 3600 sine 997 gain -40 2> "$LOG/sox-$1.stderr.txt" &
    fi
    STIM=$!
    sleep 1
    kill -0 "$STIM" 2> /dev/null || fail "sox could not play into '$DEV' (see sox-$1.stderr.txt)"
}

# The session's stimulus as a file, so the player only copies samples. -R seeds sox's noise
# generator the same every run. Channel 2 is channel 1 rotated by DELAY samples (its last
# DELAY samples first), so every repeat continues the same 480-sample offset seamlessly.
render_pink() {
    local len=$((48000 * 20)) d=$WORK/pink
    mkdir -p "$d"
    sox -R -q -n -r 48000 -c 1 -e float -b 32 "$d/ch1.wav" synth "${len}s" pinknoise gain -30 &&
        sox -R -q "$d/ch1.wav" "$d/tail.wav" trim "$((len - DELAY))s" &&
        sox -R -q "$d/ch1.wav" "$d/head.wav" trim 0 "$((len - DELAY))s" &&
        sox -R -q "$d/tail.wav" "$d/head.wav" "$d/ch2.wav" &&
        sox -R -q -M "$d/ch1.wav" "$d/ch2.wav" "$d/pink-$DELAY.wav" ||
        fail "sox could not render the pink-noise stimulus"
    PINK=$d/pink-$DELAY.wav
    echo "  stimulus $(basename "$PINK"): $(soxi -s "$PINK") frames x $(soxi -c "$PINK") ch, sha256 $(shasum -a 256 "$PINK" | cut -d' ' -f1)"
}

# On a wrong delay: the session's recording (synthetic audio only) and the stimulus played.
keep_capture() {
    mkdir -p "$KEEP"
    find "$WORK" -maxdepth 2 -name "blackhole-$1*" -exec cp {} "$KEEP/" \;
    cp "$PINK" "$KEEP/"
    echo "  kept the recording and the stimulus in $KEEP: $(ls "$KEEP" | tr '\n' ' ')"
}

stimulus_stop() {
    if [[ -n "$STIM" ]]; then
        kill "$STIM" 2> /dev/null
        wait "$STIM" 2> /dev/null
        STIM=""
    fi
}

daemon_stop() {
    [[ -n "$DAEMON" ]] || return 0
    tmo 15 "$AC2" daemon stop > /dev/null 2>&1
    for _ in $(seq 20); do
        kill -0 "$DAEMON" 2> /dev/null || break
        sleep 0.5
    done
    kill -9 "$DAEMON" 2> /dev/null
    wait "$DAEMON" 2> /dev/null
    DAEMON=""
}

cleanup() {
    stimulus_stop
    daemon_stop
    rm -rf "$WORK"
}
trap cleanup EXIT

# One ac2 call with --json and a deadline: stdout to <log>/<name>.json, stderr to
# <name>.stderr.txt. Fails the script on a non-zero exit.
ac2j() {
    local name=$1 deadline=$2
    shift 2
    tmo "$deadline" "$AC2" --json "$@" > "$LOG/$name.json" 2> "$LOG/$name.stderr.txt"
    local code=$?
    if [[ $code -ne 0 ]]; then
        cat "$LOG/$name.stderr.txt" >&2
        [[ $code -eq 142 ]] && fail "ac2 $* did not finish in $deadline s (a capture without microphone access hangs)"
        fail "ac2 $* exited $code"
    fi
}

# ac2d on its default backend: the one a macOS operator gets without naming any.
daemon_start() {
    "$AC2D" --no-autosave --recordings "$WORK" > "$LOG/ac2d-$1.stdout.txt" 2> "$LOG/ac2d-$1.stderr.txt" &
    DAEMON=$!
    for _ in $(seq 120); do
        kill -0 "$DAEMON" 2> /dev/null || fail "ac2d exited at startup (see ac2d-$1.stderr.txt)"
        tmo 5 "$AC2" --json status > /dev/null 2>&1 && return 0
        sleep 0.5
    done
    fail "ac2d did not answer within 60 s"
}

echo "== Core Audio lists '$DEV'"
listed=""
for _ in $(seq 30); do
    if system_profiler SPAudioDataType 2> /dev/null | grep -q "^ *$DEV:"; then
        listed=1
        break
    fi
    sleep 1
done
system_profiler SPAudioDataType > "$LOG/system_profiler.txt" 2>&1
[[ -n "$listed" ]] || fail "'$DEV' is not listed by Core Audio (is BlackHole installed and coreaudiod restarted?)"

echo "== microphone grant"
# TCC attributes a CLI's capture to the process at the top of its chain, the runner's
# hosted-compute-agent; the image grants it the microphone. A missing row hangs capture.
agent=/opt/hca/hosted-compute-agent
query="SELECT auth_value FROM access WHERE service='kTCCServiceMicrophone' AND client='$agent'"
user_db="$HOME/Library/Application Support/com.apple.TCC/TCC.db"
system_db="/Library/Application Support/com.apple.TCC/TCC.db"
grant=$(sqlite3 "$user_db" "$query" 2> /dev/null)
[[ "$grant" == 2 ]] || grant=$(sudo -n sqlite3 "$system_db" "$query" 2> /dev/null)
if [[ "$grant" != 2 ]]; then
    fail "no kTCCServiceMicrophone grant (auth_value 2) for $agent in the user or system TCC.db;
      capture would hang waiting for consent. docs/design/macos-ci-audio.md (Q2) has the row to insert."
fi
echo "  $agent: allowed"

problems=()
# The default backend's pass; a failure goes to problems, prefixed by the backend, so the
# later checks still run and every failure shows up.
run_backend() {
    local b=$1 code rate half stopped frames disc expected outcome found kinds ev=0
    echo "== [$b] ac2d (default backend): '$DEV' in the device list"
    daemon_start "$b-devices"
    ac2j "$b-devices" 15 devices
    kinds=$(jq -c '[.[] | .kind]' "$LOG/$b-devices.json")
    [[ "$kinds" == "[\"$b\"]" ]] || problems+=("[$b] ac2d's default backend offers $kinds, expected [\"$b\"]")
    ID=$(jq -r --arg d "$DEV" --arg b "$b" '.[] | select(.kind == $b) | .devices[] | select(.name == $d and .input and .output) | .id' \
        "$LOG/$b-devices.json" | head -1)
    daemon_stop
    if [[ -z "$ID" ]]; then
        problems+=("[$b] ac2 devices does not list '$DEV' with inputs and outputs (see $b-devices.json)")
        return
    fi
    jq -c --arg id "$ID" '.[] | .devices[] | select(.id == $id) | {id, duplex_clock, index, notes,
        rates: .input.rates_hz, buffers: .input.buffer_frames}' "$LOG/$b-devices.json"
    if [[ $b == coreaudio ]]; then
        [[ "$ID" == coreaudio:BlackHole2ch_UID ]] || problems+=("[$b] BlackHole listed as $ID")
        jq -e --arg id "$ID" '.[] | .devices[] | select(.id == $id) | .duplex_clock == "single_callback" and .index == "exact"' \
            "$LOG/$b-devices.json" > /dev/null || problems+=("[$b] BlackHole not listed as one callback with an exact index")
    fi

    echo "== [$b] ac2 selftest duplex on $ID, $BUFFER-frame buffer (silent outputs; sox plays a -40 dBFS sine)"
    stimulus_start sine
    tmo 60 "$AC2" --json selftest duplex --backend "$b" --device "$ID" --in 1-2 --outputs 2 --duration 20s \
        --buffer "${BUFFER}samples" > "$LOG/$b-selftest-duplex.json" 2> "$LOG/$b-selftest-duplex.stderr.txt"
    code=$?
    stimulus_stop
    if [[ $code -eq 142 ]]; then
        problems+=("[$b] selftest duplex did not finish in 60 s (a capture without microphone access hangs)")
    elif ! jq -c '{pass, failures, opened: (.opened | {sample_rate, buffer_frames, clock, index}), peak: .capture.peak_dbfs,
        xruns: .capture.xrun_blocks, gaps: .capture.index_gaps, disc: .capture.discontinuity_blocks}' \
        "$LOG/$b-selftest-duplex.json" 2> /dev/null; then
        cat "$LOG/$b-selftest-duplex.stderr.txt" >&2
        problems+=("[$b] selftest duplex exited $code with no report")
    else
        # The self-test reports counts, not blocks: an overload is excused only when xruns and
        # gaps are the only failures and every gap came on a block flagged DISCONTINUITY.
        # One overload is an xrun block and a gap block, so the event count is the larger.
        local st=$LOG/$b-selftest-duplex.json
        if [[ $(jq -r .pass "$st") != true ]]; then
            if [[ $JUDGE == lenient ]] && jq -e '[.failures[].reason] - ["xruns", "index_gaps"] == []
                and .capture.index_gaps <= .capture.discontinuity_blocks
                and .capture.index_regressions == 0' "$st" > /dev/null; then
                ev=$(jq '[([.failures[] | select(.reason == "xruns") | .count] | add // 0),
                    .capture.discontinuity_blocks] | max' "$st")
                runner_event "$ev" "[$b] selftest duplex: $ev flagged HAL overload(s): $(jq -c .failures "$st")"
            else
                problems+=("[$b] selftest duplex failed: $(jq -c .failures "$st")")
            fi
        fi
        if ! jq -e '.capture.peak_dbfs | length == 2 and all(. > -41 and . < -39)' "$st" > /dev/null; then
            # The sine arrives unchanged on both inputs: BlackHole is a bit-exact loop.
            problems+=("[$b] captured peak $(jq -c .capture.peak_dbfs "$st") dBFS, expected the -40 dBFS sine on both inputs")
        elif [[ $(jq -r .pass "$st") == true ]]; then
            echo "  pass"
        elif ((ev)); then
            echo "  reported runner event: $ev flagged HAL overload(s); every other check held"
        fi
    fi

    echo "== [$b] session on $ID, recording $SECONDS_REC s; delay finder on in 2 vs in 1 (sox delays in 2 by $DELAY samples)"
    render_pink
    daemon_start "$b-session"
    stimulus_start pink
    ac2j "$b-stream-open" 30 stream open --backend "$b" --device "$ID" --out-device "$ID" --in 1-2 --outputs 2 \
        --buffer "${BUFFER}samples"
    rate=$(jq -r .open.sample_rate_hz "$LOG/$b-stream-open.json")
    echo "  $rate Hz, buffer $(jq -r .open.buffer_frames "$LOG/$b-stream-open.json") frames, clock $(jq -r .open.clock "$LOG/$b-stream-open.json")"
    ac2j "$b-rec-start" 15 rec start --name "blackhole-$b" --max "$((SECONDS_REC + 60))s"
    ac2j "$b-meas-new" 15 meas new tf --name bh --ref 1 --meas 2
    ac2j "$b-meas-start" 15 meas start bh
    half=$((SECONDS_REC / 2))
    sleep "$half"
    ac2j "$b-delay-find" 30 delay find bh
    sleep "$((SECONDS_REC - half))"
    ac2j "$b-stream-status" 15 stream status
    ac2j "$b-rec-stop" 30 rec stop
    ac2j "$b-stream-close" 15 stream close
    stimulus_stop
    daemon_stop
    local sidecar
    sidecar=$(find "$WORK" -maxdepth 2 -name "blackhole-$b*.ac2rec.json" | head -1)
    [[ -n "$sidecar" ]] && jq -c '.discontinuities' "$sidecar" > "$LOG/$b-rec-discontinuities.json"

    stopped=$(jq -c '.stopped // empty' "$LOG/$b-stream-status.json")
    [[ -z "$stopped" ]] || problems+=("[$b] audio stopped: $stopped")
    frames=$(jq -r .frames "$LOG/$b-rec-stop.json")
    disc=$(jq -r .discontinuities "$LOG/$b-rec-stop.json")
    expected=$((rate * SECONDS_REC))
    echo "  recorded $frames frames (expected about $expected), $disc discontinuities"
    ((frames * 10 >= expected * 9)) || problems+=("[$b] recorded $frames frames, expected at least 90 % of $expected")
    if [[ "$disc" != 0 ]]; then
        # The recording's sidecar names each discontinuity's causes. Only xrun and gap (the
        # backend's flags for a HAL overload) are the runner's; a discontinuity whose lost
        # frames end where the previous one's block ended is the same overload.
        local dj=$LOG/$b-rec-discontinuities.json bf
        bf=$(jq -r .open.buffer_frames "$LOG/$b-stream-open.json")
        if [[ $JUDGE == lenient && -s "$dj" ]] &&
            jq -e 'length > 0 and all(.causes | length > 0 and (. - ["xrun", "gap"] == []))' "$dj" > /dev/null; then
            ev=$(jq --argjson bf "$bf" 'sort_by(.stream_sample) | reduce .[] as $d ({n: 0, end: null};
                if .end != null and ($d.stream_sample - $d.lost_frames) <= .end then . else .n += 1 end
                | .end = $d.stream_sample + $bf) | .n' "$dj")
            runner_event "$ev" "[$b] session: $ev flagged HAL overload(s): $(jq -c '[.[] | {at: .stream_sample, lost: .lost_frames, causes}]' "$dj")"
            echo "  reported runner event: $ev flagged HAL overload(s) in the recording"
        else
            problems+=("[$b] $disc discontinuities in the capture$([[ -s "$dj" ]] && echo ": $(jq -c '[.[] | {at: .stream_sample, lost: .lost_frames, causes}]' "$dj")")")
        fi
    fi
    jq -c '.finding | {outcome: .outcome.type, first: .outcome.first.delay_samples, psr_db: .confidence.psr_db,
        uncertainty: .confidence.uncertainty_samples, reasons: .outcome.reasons}' "$LOG/$b-delay-find.json"
    outcome=$(jq -r .finding.outcome.type "$LOG/$b-delay-find.json")
    found=$(jq -r '.finding.outcome.first.delay_samples // empty' "$LOG/$b-delay-find.json")
    if [[ "$outcome" != accepted ]]; then
        problems+=("[$b] delay finder: $outcome, expected an accepted $DELAY-sample delay")
        keep_capture "$b"
    elif ! jq -en --argjson f "$found" --argjson d "$DELAY" '($f - $d) | (if . < 0 then -. else . end) <= 1' > /dev/null; then
        problems+=("[$b] delay finder read $found samples, expected $DELAY ± 1")
        keep_capture "$b"
    fi
    echo "$b: selftest $(jq -c '.capture | {xruns: .xrun_blocks, gaps: .index_gaps, disc: .discontinuity_blocks}' \
        "$LOG/$b-selftest-duplex.json" 2> /dev/null), session $frames frames, $disc discontinuities, delay $found" \
        >> "$LOG/compare.txt"
}

: > "$LOG/compare.txt"
run_backend coreaudio
echo "== summary"
cat "$LOG/compare.txt"

if [[ -n "$LOOP" ]]; then
    echo "== [coreaudio] exact index: impulses out 1 -> in 1, each back at T + stated latency"
    # coreaudio-loop checks the same guards itself; this is the script's own refusal.
    [[ "${GITHUB_ACTIONS:-}" == true && "${RUNNER_ENVIRONMENT:-}" == github-hosted ]] ||
        fail "coreaudio-loop plays only on a GitHub-hosted runner"
    JUDGE=$JUDGE MAX_EVENTS=$MAX_EVENTS tmo 300 "$LOOP" loop > "$LOG/coreaudio-loop.txt" 2>&1
    code=$?
    grep -E '^(device|listed|RESULT|probe|PASS|FAIL|EVENTS)' "$LOG/coreaudio-loop.txt"
    ev=$(sed -n 's/^EVENTS \([0-9]*\)$/\1/p' "$LOG/coreaudio-loop.txt")
    if [[ $code -eq 0 && $JUDGE == lenient && ${ev:-0} -gt 0 ]]; then
        runner_event "$ev" "[coreaudio] exact-index loop: $ev flagged HAL overload(s) (see the cycles' breaks in coreaudio-loop.txt)"
    elif [[ $code -eq 3 ]]; then
        runner_event "$ev" "[coreaudio] exact-index loop: $ev flagged HAL overload(s), over the limit on its own"
    elif [[ $code -ne 0 ]]; then
        problems+=("[coreaudio] exact-index loop exited $code (see coreaudio-loop.txt)")
    fi
fi

if ((${#events[@]})); then
    echo "== runner events (lenient judging: flagged HAL overloads, reported, not judged)"
    printf 'reported runner event: %s\n' "${events[@]}"
fi
if ((${#problems[@]})); then
    printf 'FAIL: %s\n' "${problems[@]}" >&2
    exit 1
fi
if ((EVENT_COUNT > MAX_EVENTS)); then
    echo "FAIL: runner too loaded to judge: $EVENT_COUNT flagged HAL overloads in this run (more than $MAX_EVENTS); \
every check outside them held. Not a product failure: rerun the job." >&2
    exit 1
fi

# AC2_BLACKHOLE_SKIP_REVOKE keeps the grant, for repeated runs on one runner
# (macos-blackhole-loop.sh).
if [[ -n "$LOOP" && -z "${AC2_BLACKHOLE_SKIP_REVOKE:-}" ]]; then
    # Last, because it takes the runner's microphone grant away: what a request and an open
    # do when nobody has decided. The request runs on a thread of its own, bounded at 10 s;
    # the whole call is bounded again here in case the status query itself blocks.
    echo "== [coreaudio] microphone grant revoked: does the request return, does an open?"
    tccutil reset Microphone > /dev/null 2>&1
    sudo -n sqlite3 "$system_db" "DELETE FROM access WHERE service='kTCCServiceMicrophone'" 2> /dev/null
    sqlite3 "$user_db" "DELETE FROM access WHERE service='kTCCServiceMicrophone'" 2> /dev/null
    sudo -n killall tccd 2> /dev/null
    killall tccd 2> /dev/null
    sleep 2
    tmo 60 "$LOOP" consent > "$LOG/coreaudio-consent.txt" 2>&1
    code=$?
    cat "$LOG/coreaudio-consent.txt"
    [[ $code -eq 142 ]] && echo "  (the consent check itself did not finish in 60 s)"
fi
if ((EVENT_COUNT)); then
    echo "== BlackHole ($DEV): pass, $EVENT_COUNT reported runner event(s)"
else
    echo "== BlackHole ($DEV): pass"
fi
