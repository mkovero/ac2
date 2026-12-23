#!/usr/bin/env bash
# Deploy check: capture the rig's state before the daemon stops, compare after it starts,
# and fail loudly on any difference (docs/rigs/pupu.md, "Deploying a build").
#
#   deploy-check.sh capture <file> [--force] [options] [-- <ac2 global args>]
#   deploy-check.sh compare <file> [options] [-- <ac2 global args>]
#
# Order: capture (daemon running) → stop ac2d, swap, start → reopen the stream as the
# operator had it (x86 rig; salvage first if the session format changed) → compare.
# Options (all in `deploy-check.sh --help`): --ac2 PATH, --remote HOST[:PORT], --key-dir DIR,
# --config-dir DIR, --data-dir DIR, --no-files (another host: daemon-visible checks only),
# --expect-proto N, --expect-session-format N, --expect-rig-format N, --expect-cal-format N,
# --expect-rig-logs-format N,
# --expect-max-level DBFS, --allow-new GLOB, --skip CHECK. After `--` only ac2's global options
# (--remote, --key-dir, --timeout, --ctrl-endpoint, --data-endpoint).
#
# Read-only towards the daemon: `ac2 --json status` and `ac2 --json state dump` only. Logs
# are read for their row count, run number and format header; their rows are never printed.
# Exit 0: every check ok; 1: a DIFF or NOT CHECKED (or, for capture, an item not read);
# 2: unusable arguments, an unusable capture file (or capture over one without --force), or
# no python3. Not for Windows.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
if ! command -v python3 >/dev/null 2>&1; then
    echo "deploy-check: python3 is required (it reads the JSON; jq is not assumed)" >&2
    exit 2
fi
exec python3 -I "$here/deploy_check.py" "$@"
