# ac2 — agent notes

Open-source (MIT) live dual-channel analyzer for PA tuning. Clean-slate successor to `ac`
(`~/src/ac`). Start from `STATUS.md` (where things stand, which file answers what);
`docs/design/open-questions.md` for settled decisions (top table) and open technical questions.

## Build
```
cargo build --workspace
cargo nextest run --workspace        # quick tier (see Tests)
cargo test --workspace --doc         # doctests (nextest skips them)
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```
Toolchain pinned in `rust-toolchain.toml`. Edition 2024. Each crate's integration tests are one
binary, `tests/it/` (a module per area; `ac2-traces`: `tests/traces/`): `cargo test -p ac2d --test it leq::`. A test that needs
its process to itself (global allocator, process CPU time) stays a separate file in `tests/`.

## Tests
Tests named `slow_…` need ~5 s+ of real time (Leq windows, recovery backoffs, drift, end-to-end
app runs). Profiles in `.config/nextest.toml`:
- **Quick tier** (default, skips `slow_*`): iteration and pre-commit/pre-push; add
  `cargo test --workspace --doc` when docs changed.
- **Full tier** (`--profile full` + doctests): only when the operator asks, for a release
  build, or for a wire/daemon change on its branch. CI runs the quick tier on every push; the
  full tier on `gh workflow run ci.yml --ref <branch> -f full=true` (Linux only).
- nextest `-j` = test threads; build jobs `--build-jobs N`. One area: `-p ac2d -E 'test(/^leq::/)'`.

## Crate map
| crate | role |
|---|---|
| `ac2-core` | pure DSP/acoustics math (MTW, delay finder, spectrum/RTA, SPL, rolling Leq, sweep, mic curves, generator); no I/O, no threads, `forbid(unsafe_code)` |
| `ac2-resampler` | position-driven fractional resampler for ratios near 1 (re-timing a capture onto another clock): Kaiser-sinc polyphase kernel, 64.64 fixed-point positions; `servo`: Kalman clock servo from capture stamps and audio delays onto the media clock; pure math, no I/O, `forbid(unsafe_code)` |
| `ac2-audio` | backend trait + capabilities, sample-indexed blocks; jack (Linux only), asio (Windows, azo), coreaudio (macOS), fake, replay (a recording as a capture-only device) |
| `cahal` | external: github.com/mkovero/cahal, crates.io — Core Audio HAL binding (macOS); ac2-audio's `coreaudio` backend runs on it |
| `ac2-proto` | typed protocol: commands, events, frame headers, version; the SPL log CSV format (`spl_log`) |
| `ac2-zmq` | the only crate linking libzmq: safe typed sockets, CURVE behind `SecureContext` (ZAP handler first) |
| `ac2-client` | async client |
| `ac2-discovery` | mDNS advert (`_ac2._tcp`, network mode only) and browse; names rigs, never trusts them |
| `ac2d` | daemon (`ac2d` binary): session, jobs, state, calibration store, autosave, SPL log and Leq history |
| `ac2-cli` | CLI (`ac2` binary); `ac2 selftest duplex` opens `ac2-audio` in process (no daemon) |
| `ac2-room` | room plans: validation, mirror axes, FOH-relative readout, suggested mic positions (Lloyd over zones, Tuning / ISO 3382-1 presets); geometry only, no I/O, `forbid(unsafe_code)` |
| `ac2-traces` | stored traces and their math, text import/export, band log files, session files, raw capture files (f32 WAV/RF64 + sidecar) |
| `ac2-archive` | `.ac2session` archives: pack a session folder, unpack within size/entry limits, SHA-256 (no DSP, so the app links it) |
| `ac2-paths` | platform config / data / log dirs, atomic writes, the tracing subscriber (`log.rs`), systemd notifier (`notify.rs`) (daemon and UI) |
| `ac2-scene` | pure display truth: every displayed number/string, tested headless |
| `ac2-plot` | wgpu renderer for scenes; places pixels, never computes values |
| `ac2-ui` | desktop app (`ac2-ui` binary): reducer, scoped key table, dialogs; starts the `ac2d` beside it (`spawn.rs`), links no daemon or audio crate; its own code uses no DSP (`tests/it/no_dsp.rs`) |
| `ac2-e2e` | tests only: the app driven against an in-process fake-backend `ac2d` (`sim_daemon`), and the simulated rig spawned from the built `ac2d` |
| `ac2-testkit` | golden vectors from `tools/refgen`, tolerance compare; golden images (feature `image`) |
| `packaging/` | per-OS packaging scripts and icon, run by `.github/workflows/release.yml` |
| `testing/` | per-platform tester guides; release binaries beside them are git-ignored |
| `tools/` | `refgen` (golden vectors), `protocol` (Python cross-language fixtures), `release` (smoke scripts), `experiments`, `crosscheck` (REW / OSM cross-check), `jack-dut` (software device under test), `wine-asio` (ASIO under Wine), `latency` |

## Rules
- No compatibility shims, no stringly-typed modes/commands (serde enums), no trait default
  returning `Ok` for an unsupported operation.
- Comments explain why the math/physics requires something — never issue numbers or history.
- `ac` is a source of ideas and test material, never code to copy file-for-file, and never
  the oracle for expected results (use `tools/refgen` / analytic models).
- Put a new dependency in the crate's own `Cargo.toml`. One used by several crates lives in the
  root `[workspace.dependencies]` (members: `x = { workspace = true, features = [..] }`), and
  only one branch at a time edits that table.
- Audio callback: no allocation, locks or syscalls.
- CI must stay green: after pushing, check the run (`gh run list --branch main`). Pushes run
  Linux only. macOS/Windows are frozen until the operator has test machines for them: no
  all-OS runs (`-f all_os=true`), no work on their backends or packaging, no chasing their CI
  flakes. Their code must still build where Linux CI checks it; a wire or daemon change gets
  the Linux full tier on its branch (`gh workflow run ci.yml --ref <branch> -f full=true`).
- Any change to what goes on the wire bumps `PROTO_VERSION` (pre-1.0: no compatibility);
  `fixtures/protocol/WIRE_LOCK` and its test enforce it.
- Hover text: one line, at most 80 characters (a list: at most 4 short lines). Say what the
  thing is or its state, with at most one key. Explanations go to the user guide.

## Context budget
What an agent reads stays in its context for the rest of the session; keep reads bounded.
- Locate before reading: `grep -n` the symbol, then read about 60 lines around it. Never page
  through a file top to bottom. Big docs (`PLAN.md`, `docs/protocol.md`, `docs/user-guide.md`):
  `grep -n '^#'` first, read one section.
- Type names repeat across crates (`State`, `Transfer`, `Stimulus`, `Rig`, …): grep the definition
  in one crate, `grep -rnE 'pub (struct|enum) X\b' crates/<crate>`.
- Iterate with `cargo nextest run -p <crate> <filter>`; quick tier before commit/push (see *Tests*).
  Long commands run in the background (notified on exit) — no `until`/`sleep` polling loops.
- UI changes: assert the `ac2-scene` text first; view a snapshot PNG only for the final look.
- UI-only tests (`ac2-ui` builds no ac2d/audio; e2e tests with a daemon are `-p ac2-e2e`):
  `cargo nextest run -p ac2-ui -E 'test(/^ui::/)'`.
- Models: every agent (builder, reviewer, planner, workflow agent) runs on Opus: pass
  `model: "opus"`. Fable is not used for anything.
- Delegation: one task per agent with the files and functions named in the brief; the agent
  ends when the task is done. Unrelated follow-ups go to a fresh agent, not via SendMessage.

## Audio safety
- Never emit sound on real hardware from automated runs. Tests and `ac2 selftest` output silence on
  real devices unless an explicit `--emit` flag with a typed level is given; agents never
  pass it. Use the fake backend or a JACK dummy server (`jackd -d dummy`) for testing.
- Any emitting code path enforces a global maximum level and fades out on stop.

## Project tracking (pm)

Open work for this repo is tracked as GitHub issues (labels `next`, `blocked`, `needs-parts`, `cross-project`) on the owner's cross-project board. Keep them current:

- A commit that finishes an issue: put `Fixes #N` in the message. Pushing to the default branch closes it, and the board moves it to Done.
- Progress worth knowing, or a finding that changes an issue: `gh issue comment N`.
- A new blocker: add the `blocked` label and comment on what it waits for. Waiting on parts: add the `needs-parts` label. Add a line to `bom/needs.csv` only after the owner confirms the part is really needed (existing BOMs and baskets are mostly already ordered).
- Don't open, close or reprioritise issues on your own beyond the above. Propose them to the owner; a weekly `/pm` report covers the rest.
- The repo's status docs stay the detailed source of truth; the issues are the short list.
