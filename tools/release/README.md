# tools/release

Scripts the release and all-OS CI runs use (`.github/workflows/`); each file's header has its usage.

| file | what it does |
|---|---|
| `check-windows-deps.ps1` | fails if a Windows executable imports the Visual C++ runtime DLLs (the build links the static CRT) |
| `coreaudio-loop/` | standalone crate (not a workspace member, it emits impulses): exact-index check of the Core Audio backend on BlackHole's own loop |
| `deploy-check.sh` | at a rig deploy: `capture` the daemon's state before the stop, `compare` after the start and the stream reopened; one `ok` / `DIFF` / `NOT CHECKED` line per check (PROTO and formats, max level and bound, calibrations and mic curves, rig meters, monitor at start, network, measurements and traces, rig meter logs continuing, new set-aside files), exit 1 on any difference; read-only, `python3` (`deploy_check.py`) for the JSON, no jq; tested in `crates/ac2-cli/tests/it/deploy_check.rs` |
| `fetch-libsodium.sh` | vendors the prebuilt MSVC libsodium for Windows builds and prints its directory for `SODIUM_DIST_DIR` |
| `first-measurement.sh` | times a clean install of the Linux tarball to a first transfer measurement on the simulated rig, in a temp HOME |
| `loc-check.sh` | fails if any `crates/**/*.rs` is over 1000 lines (CI's rustfmt job) |
| `ci-docs-only.sh` | says whether a push changes only documentation no test reads, so CI skips its long jobs (`changes` in `ci.yml`) |
| `macos-blackhole.sh` | runs the macOS binaries on BlackHole 2ch: device list, duplex self-test, a recorded daemon session, `coreaudio-loop`, a revoked mic grant; `AC2_BLACKHOLE_JUDGE=lenient` (CI) reports up to 2 flagged runner overloads instead of failing |
| `macos-blackhole-loop.sh` | runs `macos-blackhole.sh` N times on one hosted runner, one summary line each, to measure how often the runner overloads |
| `windows-asio.ps1` | runs the Windows binaries on FlexASIO over VB-CABLE: ASIO device list, duplex self-test, a recorded daemon session |
