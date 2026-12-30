# phone-as-webcam benchmark harness

Initial benchmark harness for the paper evaluation plan
(`paper-candidate/benchmark-matrix-and-evaluation-plan.md`). It runs a
config-described matrix of `phone-as-webcam-host` sessions, parses each host's
`RunSummary` (`--dump <run_dir>/summary.txt`, falling back to stdout), derives
run-level metrics, and writes reproducible CSV/JSON/JSONL/Markdown artifacts.

This phase covers **host summary metrics** (throughput, frame loss, decode
errors, audio counters, bitrate, wall-clock elapsed), **optional host-side
per-stage latency profiling** (`profile_latency`: invokes the host with
`--profile-latency` and parses `latency:`/`latency_<stage>:`/`latency_startup:`
summary lines into stable columns), **optional phone battery/temperature
sampling via ADB** (`adb shell dumpsys battery` at a configurable interval,
with start/end/delta/max row metrics and a per-run `phone_battery.csv`), and
**optional host process CPU/RAM sampling** (`host_sampling`: periodic
best-effort process-tree CPU time and resident working set, with row metrics
and a per-run `host_resources.csv`). Host GPU counters, glass-to-glass latency,
sender logcat capture, and glass/quality captures are explicitly left to the
next phase (see [Limitations and follow-up](#limitations-and-follow-up)).
Latency profiling measures host-side monotonic stages only, not
glass-to-glass user-perceived latency.

The harness uses only the Python 3 standard library (validated on Python 3.13)
and works on Windows and POSIX. It does not modify repository source, tests,
Cargo files, or git state.

## Files

| Path | Purpose |
|---|---|
| `tools/bench/bench.py` | CLI harness, config validation, parser, metric derivation, output writers |
| `tools/bench/matrix.example.json` | 3-case example matrix aligned with Tier A/B (all placeholders) |
| `tools/bench/README.md` | This document |
| `tools/bench/tests/test_bench.py` | `unittest` suite (validation, parsing, math, CLI, fake-host, fake-ADB, host-sampling, and latency-profiling end-to-end tests) |
| `tools/bench/.gitignore` | Ignores local `results/`, `out/`, and Python caches |

## Prerequisites

- Python 3.10+ (3.13 tested), standard library only.
- Rust host built or buildable (`cargo run -p phone-as-webcam-host --` by
  default) for real runs. `--list` and `--dry-run` never execute the host or
  ADB and require no phone.
- Optional phone sampling: an `adb` executable (or `phone_sampling.adb_cmd`
  command prefix) and an attached/authorized Android device when
  `phone_sampling.enabled` is `true`. Set the environment variable named by
  `phone_sampling.adb_serial_env` (default `PAW_BENCH_ADB_SERIAL`) to select a
  device, or leave it unset to omit `-s` and let ADB use its default connected
  device. Never store the serial value in config or artifacts.
- Optional host sampling: no extra Python dependency (`host_sampling.enabled`
  defaults to `false`). On Windows the harness uses `ctypes` calls to
  `kernel32`/`psapi` (Toolhelp32 process snapshot, `GetProcessTimes`,
  `GetProcessMemoryInfo`); on POSIX/Linux it reads `/proc` (`stat`/`statm`).
  Other platforms without either path record `host_sampler_error` and leave
  metrics null instead of failing runs. Use a prebuilt host binary for
  accurate host resource metrics because the default `host_cmd` launches
  `cargo` (a warning is recorded; see
  [Host sampling block](#host-sampling-block-optional)).
- A reachable phone session for real runs, e.g. USB via ADB forwarding
  (`adb forward tcp:14699 tcp:4699`, then `--connect 127.0.0.1:14699`) or a
  same-AP Wi-Fi endpoint. Keep real LAN IPs/UIDs/passcodes/serials out of
  committed files and shared artifacts.
- For virtual-camera sink measurements (MF/DS), configure the consumer and
  camera registration separately; this harness selects host flags only.

## Quick start

Run from the repository root (the harness always starts the host with the
repository root as its working directory so `cargo run` resolves workspace
packages):

```powershell
# List cases and planned run counts (no host execution, no phone needed)
python tools/bench/bench.py --config tools/bench/matrix.example.json --list

# Print planned run commands and timeouts (no host execution)
python tools/bench/bench.py --config tools/bench/matrix.example.json --dry-run

# Real matrix run; default config lookup is matrix.example.json next to bench.py
python tools/bench/bench.py --config tools/bench/matrix.example.json
python tools/bench/bench.py --config tools/bench/matrix.example.json --only tierA_h264_720p30_none
python tools/bench/bench.py --config tools/bench/matrix.example.json --tag tierA
python tools/bench/bench.py --config tools/bench/matrix.example.json --out D:\tmp\paw-bench
python tools/bench/bench.py --list                       # uses matrix.example.json

# Tests
python -m unittest discover -s tools/bench/tests -v
```

Filters:

- `--only <case-name>` is repeatable; unknown names are a fatal config error.
- `--tag <tag>` is repeatable (OR match within `--tag`, AND when combined with
  `--only`). No matching cases prints a message and exits 0.
- `--out <dir>` overrides `out_dir` and resolves relative to the current
  working directory. Without `--out`, the config's `out_dir` resolves relative
  to the config file's directory (so the example writes under
  `tools/bench/results/`).

Other CLI flags: `--include-peer` (privacy opt-in, see below), `--keep-media`
(keep raw host media dumps), `--version`, `--help`. `--dry-run` and `--list`
are mutually exclusive and never create output directories or run the host or
ADB. There is intentionally **no** `--adb-serial` CLI flag; the optional ADB
serial is read only from the environment variable named by
`phone_sampling.adb_serial_env` so it is never stored in row/log artifacts.

## Configuration schema

The config is a JSON object. All top-level and case keys are validated; unknown
keys are rejected with a clear error. Passcode keys (any key containing
`passcode`, case-insensitively, including nested metadata/env) and
`--passcode` in `extra_args` are rejected outright because the harness must
never store passcodes. JSON `NaN`/`Infinity` constants are rejected.

### Top-level fields

| Field | Type | Default | Notes |
|---|---|---|---|
| `host_cmd` | string or array of strings | `["cargo","run","-p","phone-as-webcam-host","--"]` | Command prefix; harness flags are appended. Strings are split with shell-like quoting. Prefer arrays for Windows paths. |
| `connect` | string `host:port` | none (required unless every case sets it) | Default connect endpoint for cases; IPv6 bracketed form allowed. Example uses loopback/RFC 5737 placeholders only. |
| `out_dir` | string | `"results"` | Output root, resolved relative to the config file directory unless `--out` overrides it. |
| `warmup_seconds` | integer >= 0 | `30` | Duration of each warm-up host `--seconds`. Must be >= 1 when `warmup_runs > 0`. |
| `warmup_runs` | integer >= 0 | `1` | Discarded warm-up runs per case (run before measured repeats). Set `0` to disable. |
| `duration_seconds` | integer >= 1 | `60` | Measured run host `--seconds`; must be >= 1 (host `--seconds 0` runs indefinitely). |
| `repeats` | integer >= 1 | `1` | Default measured runs per case. |
| `timeout_margin_seconds` | finite number >= 0 | `60` | Safety timeout = requested run seconds + this margin; timed-out hosts are killed and recorded. |
| `metadata` | JSON object | `{}` | Free-form run metadata (e.g. device/host/commit/network). Stored in every row (`metadata`) and CSVs as flattened `meta_<key>` columns. Keep sanitized. |
| `env` | object string→string | `{}` | Extra child-process environment variables for all runs. No passcode keys. |
| `phone_sampling` | object | `{"enabled": false, "adb_cmd": ["adb"], "adb_serial_env": "PAW_BENCH_ADB_SERIAL", "interval_seconds": 5.0}` | Optional per-run ADB battery/temperature sampling; see below. |
| `host_sampling` | object | `{"enabled": false, "interval_seconds": 1.0}` | Optional per-run host process-tree CPU/RAM sampling; see below. |
| `profile_latency` | boolean | `false` | Invoke the host with `--profile-latency` (for cases where the effective value is `true`) and parse host latency summary lines into stable `latency_*` columns; see [Latency profiling](#latency-profiling-optional). Non-boolean values are rejected. |
| `cases` | non-empty array | required | Case definitions below. |

### Phone sampling block (optional)

```json
"phone_sampling": {
  "enabled": false,
  "adb_cmd": ["adb"],
  "adb_serial_env": "PAW_BENCH_ADB_SERIAL",
  "interval_seconds": 5.0
}
```

| Field | Type | Default | Notes |
|---|---|---|---|
| `enabled` | boolean | `false` | Non-boolean values are rejected. When `false`, ADB is never invoked and no `phone_battery.csv` is created; row fields are `phone_sampling_enabled=false` and null metrics. |
| `adb_cmd` | string or array of strings | `["adb"]` | Same splitting/validation conventions as `host_cmd`. Harness appends optional `-s <serial>` (from the env var below) then `shell dumpsys battery`. Must not embed `-s`, `--serial`, or `--serial=...`; serial values are not accepted in config. |
| `adb_serial_env` | environment variable name | `"PAW_BENCH_ADB_SERIAL"` | Must match `[A-Za-z_][A-Za-z0-9_]*`. At runtime the harness reads that variable from its own process environment; a non-empty value is passed to ADB as `-s <value>`, and unset/empty omits `-s` so ADB picks the default device. The value is never written to config snapshots, metadata, rows, logs, or CSVs, and is redacted from stored error text. |
| `interval_seconds` | finite number >= `0.1` | `5.0` | Delay between background ADB polls while the host runs (best effort; each poll includes the ADB command's own runtime). |

Unknown keys inside `phone_sampling`, passcode keys, and keys containing
`serial` other than `adb_serial_env` (for example `adb_serial` or `serial`) are
rejected with a clear config error. `metadata.json` records only the normalized
`phone_sampling` state (`enabled`, `interval_seconds`) plus `config_snapshot`
(which contains `adb_serial_env` name, never its value).

### Host sampling block (optional)

```json
"host_sampling": {
  "enabled": false,
  "interval_seconds": 1.0
}
```

| Field | Type | Default | Notes |
|---|---|---|---|
| `enabled` | boolean | `false` | Non-boolean values are rejected. When `false`, no host process is sampled, no `host_resources.csv` is created, and row fields are `host_sampling_enabled=false` with null metrics. |
| `interval_seconds` | finite number >= `0.1` | `1.0` | Delay between background process-tree samples while the host runs (plus an immediate sample right after spawn). |

Unknown keys inside `host_sampling`, non-object values, non-boolean `enabled`,
non-finite or out-of-range intervals, and passcode keys (rejected globally for
all config) produce a clear config error. `metadata.json` records only the
normalized `host_sampling` state (`enabled`, `interval_seconds`).

When enabled:

- The harness starts a background daemon thread (`host-sampler`) immediately
  after spawning the host process and samples the host root PID plus all live
  descendants (best-effort process tree): immediately after spawn, then every
  `interval_seconds`. On Windows it uses `ctypes` `kernel32`
  `CreateToolhelp32Snapshot`/`Process32FirstW`/`Process32NextW` parent-PID walk
  with `GetProcessTimes` (kernel + user CPU time across all threads) and
  `psapi.GetProcessMemoryInfo` (`WorkingSetSize`). On POSIX/Linux it walks
  `/proc/<pid>/stat` parent PIDs and sums `utime + stime`, reading
  `/proc/<pid>/statm` resident pages for RSS. CPU time and RSS are summed across
  the sampled tree; `process_count` is the number of live processes successfully
  included in that sample.
- No final post-exit sample is possible after `Popen.wait` returns, so periodic
  samples (including the immediate first sample) are used. The sampler is
  stopped and joined via `threading.Event` when the run ends, and on timeout the
  host process tree is killed before the sampler is stopped. Sampling failures
  (missing PID, backend unavailable or platform without Windows APIs/`/proc`,
  access error, etc.) are recorded per sample in `host_resources.csv` (`error`
  column) and aggregated into `host_sampler_error`; they never fail or abort a
  run or matrix, and unavailable metrics stay null/blank.
- **Cargo wrapper warning**: the default `host_cmd` is `cargo run ...`, so the
  launched process is `cargo`, which spawns the actual host binary as a child.
  Process-tree sampling includes live descendants, but `cargo`'s own CPU/RSS
  and any build/rustc activity still pollute the metrics, and descendants that
  exit between samples can be missed. When the first token of `host_cmd` is
  `cargo`/`cargo.exe` (including a full path), the harness records
  `host_sampler_warning`: `host_cmd launches cargo; use a prebuilt host binary
  for accurate process-tree resource metrics or ensure child processes are
  included`, while still sampling what it can. For publication-quality numbers,
  build the host once (`cargo build --release -p phone-as-webcam-host`) and set
  `host_cmd` to the prebuilt binary so no wrapper is measured.
- **Short runs and caveats**: if the host exits after only one CPU sample (for
  example a short run relative to `interval_seconds`), `host_cpu_pct_mean`,
  `host_cpu_pct_max`, and `host_cpu_time_total_s` stay null/blank while RSS
  metrics are still reported. See
  [Derived metric definitions](#derived-metric-definitions) for exact formulas,
  per-core `host_cpu_pct` semantics, RSS vs private/commit memory, and sampling
  overhead.

### Latency profiling (optional)

Top-level `profile_latency` is a boolean defaulting to `false`; each case may
override it with its own boolean `profile_latency` (non-boolean values are
rejected). When the effective case value is `true`, the harness appends
`--profile-latency` to the host command (after the harness-managed flags and
before `extra_args`); `--profile-latency` is a reserved harness-managed flag
and is rejected inside `extra_args`. A host binary built from a commit that
supports the current host CLI flag is required: older host binaries reject
unknown `--profile-latency` rather than ignoring it, so leave the option
`false` (or keep `host_cmd` pointed at a compatible binary) for older hosts.
The example matrix documents `"profile_latency": false`; enable it explicitly
in evaluation configs. When disabled, the host command is byte-identical to
the pre-flag command and no latency text is expected in the summary.

Emission condition and summary lines:

- The host emits `latency:`, `latency_<stage>:`, and `latency_startup:` lines
  only when profiling was enabled; a disabled or older host summary has none
  of these lines, parses exactly as before, and leaves every `latency_*`
  column null/blank. The host prints latency lines only after a session summary
  is built; failed-before-summary runs (missing summary / connection or
  handshake failure) leave the latency columns null/blank as well.
- Warm-up runs still include profiling when enabled; warm-up rows carry latency
  values like any other row and remain in CSV/JSON for audit. `summary.md` only
  aggregates measured runs, and `analyze.py` excludes warm-up rows by default
  (`--include-warmup` opts in).
- Parsing is per-line and only keys present in the summary are returned by
  `parse_summary`; rows/CSV always expose the stable latency block with
  `null`/blank for absent stages or disabled/missing summaries (never coerced
  to `0`). Malformed numeric tokens are preserved as raw strings in the row
  instead of crashing or silently dropping evidence.
- `latency: enabled=1 frames=<N> epochs=<E>` maps to integer columns
  `latency_enabled` (`1`), `latency_frames` (`N`, decoded output frames with a
  trace; the decode-stage population, not RX count), and `latency_epochs` (`E`,
  max stream epoch seen; `0` when no decoded samples).
- `latency_<stage>: n=<N> p50_ms=<x.xxx> p95_ms=<x.xxx> p99_ms=<x.xxx>
  mean_ms=<x.xxx> max_ms=<x.xxx>` maps per stage to integer
  `latency_<stage>_n` and float milliseconds `latency_<stage>_p50`,
  `latency_<stage>_p95`, `latency_<stage>_p99`, `latency_<stage>_mean`,
  `latency_<stage>_max` for the nine known stages: `rx_to_enqueue`,
  `queue_wait`, `worker_prep`, `decode`, `decode_to_handoff`, `sink_wait`,
  `publish`, `rx_to_decode`, `rx_to_publish`. The host omits a stage line when
  it has zero samples, so absent stages stay null/blank.
- `latency_startup: <key>=<x.xxx> ...` maps to optional float millisecond
  columns `latency_connect_to_first_rx_ms`,
  `latency_handshake_to_first_rx_ms`,
  `latency_connect_to_first_decode_ms`,
  `latency_handshake_to_first_decode_ms`,
  `latency_connect_to_first_publish_ms`, and
  `latency_handshake_to_first_publish_ms`. Only the subset with available
  checkpoints is emitted; `*_publish_ms` is absent when `video_sink=none` or no
  publish succeeded. An empty `latency_startup:` line (no keys) emits nothing
  and is not an error; absent keys are never zero-filled.

Caveats and units:

- **Host-side monotonic only, not glass-to-glass.** All stage timings use host
  `Instant` monotonic timestamps from host receipt of a complete video message
  through host SHM publish completion. They exclude phone capture/encode,
  network/ADB transit before host RX, consumer/virtual-camera reads, and
  display. `--video-sink none` omits `decode_to_handoff`, `sink_wait`,
  `publish`, and `rx_to_publish` lines (and the `*_publish_ms` startup keys);
  `rx_to_decode` is then the host-side ceiling. Stage keys are formatted in
  milliseconds with three decimals.
- **Stage `n` can differ.** Skipped/pre-IDR/config frames and teardown flush
  frames produce no samples; decoded-queue drops and publish failures can
  make later-stage counts smaller than `latency_frames` or the `decode` count.
  Always use each stage's `_n` as its denominator and the existing frame/drop/
  error counters to explain losses; do not infer loss from profile counts alone.
- **Percentile quantization.** `p50`/`p95`/`p99` are nearest-rank estimates
  over fixed log-linear histogram buckets (16 sub-buckets per power-of-two
  octave; exact below 16 ns): worst-case relative half-width is about ±3.1%
  for durations >= 16 ns. Sample count `n`, `mean`, and `max` are exact
  (nanosecond accumulation; overflow bucket saturates while `max` stays exact).
- **Startup timings.** `connect_to_first_*` starts inside `run_session_inner`
  before connect (discovery time, when performed via `discover --connect-uid`,
  is outside this measurement); `handshake_to_first_*` is measured from
  handshake send. These values are distinct from harness `elapsed_seconds` and
  are absent (not zero) when the corresponding checkpoint did not occur.
- **Warm-up and ack attribution.** Profiles run on warm-up runs too (excluded
  from `summary.md` and by default from `analyze.py`). In `AckMode::DecodeStart`
  the 0x09 timing ack is included in `worker_prep`; in `AckMode::Receive` it is
  sent in RX within `rx_to_enqueue` (totals are unchanged).

Normalized top-level and per-case `profile_latency` values appear in
`metadata.json` (`config_snapshot`, plus top-level `profile_latency`).

### Case fields

Required factor fields for each case:

| Field | Type / allowed values |
|---|---|
| `name` | Unique string matching `^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$` (safe run-directory component) |
| `codec` | `1` (H.264) or `2` (HEVC) |
| `width`, `height` | integers >= 1 |
| `fps` | finite number >= 1 |
| `audio` | `0` or `1` (JSON boolean accepted, normalized to int) |
| `video_sink` | `"none"` or `"shm"` |
| `video_decoder` | `"auto"`, `"hardware"`, `"software"`, `"hw"`, or `"sw"` |
| `decoder` | `"native"` or `"null"` |
| `audio_output` | non-empty string (`"none"`, `"default"`, or device-name substring) |

Optional case fields:

| Field | Type | Behavior |
|---|---|---|
| `repeats` | integer >= 1 | Overrides top-level repeats. |
| `duration` or `duration_seconds` | integer >= 1 | Overrides top-level measured duration; specify at most one alias. |
| `warmup_seconds`, `warmup_runs` | integer >= 0 | Per-case warm-up overrides. |
| `connect` | `host:port` | Per-case connect override (e.g. USB vs Wi-Fi placeholder). |
| `extra_args` | array of strings or string | Extra host flags appended after harness-managed flags. Harness-managed flags (`--connect`, `--width`, `--height`, `--fps`, `--codec`, `--audio`, `--seconds`, `--dump`, `--video-sink`, `--decoder`, `--video-decoder`, `--audio-output`, `--passcode`, `--profile-latency`, `--help`) are rejected. Non-managed flags such as `--queue-bytes`, `--ack-mode`, or `--shm-name` are allowed. Use the `profile_latency` config field, not `extra_args`, for latency profiling. |
| `profile_latency` | boolean | Per-case override of top-level `profile_latency`; non-boolean rejected. When effective value is `true`, `--profile-latency` is appended to the host command. |
| `tags` | array of non-empty strings | Used by `--tag` and recorded in rows. |
| `env` | object string→string | Per-case environment overrides merged over top-level `env`. |
| `metadata` | JSON object | Case-level free-form metadata, stored as `case_metadata` and flattened `case_meta_<key>` CSV columns. |

Case keys not listed above (including `passcode`) are rejected.

## Execution model

For each case, the harness builds a schedule: `warmup_runs` runs with
`--seconds warmup_seconds` (discarded), then `repeats` runs with
`--seconds duration_seconds` (measured). Each run receives a unique directory:

```text
<out_root>/<YYYYMMDDTHHMMSSZ>[-NN]/<case-name>/<warmup-NN|run-NN>/
```

Measured runs use `run-01`..`run-NN` with `run_index` 1..N; warm-up runs use
`warmup-01`.. and `run_index = 0`. `run_order` counts runs within the case
(warm-ups first).

Each host invocation is assembled with explicit flags:

```text
<host_cmd...> --connect HOST:PORT --width W --height H --fps F --codec 1|2
  --audio 0|1 --seconds N --video-sink none|shm --decoder native|null
  --video-decoder auto|hardware|software --audio-output MODE --dump <run_dir>
  [--profile-latency when profile_latency is true]
  <case extra_args...>
```

- The child process inherits the environment plus top-level and case `env`
  overrides, with `stdin` closed (`DEVNULL`), stdout/stderr redirected to
  `stdout.log`/`stderr.log` in the run directory, and cwd set to the repository
  root.
- Safety timeout is `requested_seconds + timeout_margin_seconds`. On timeout
  the process tree is killed (`taskkill /F /T` on Windows, process-group
  `SIGKILL` on POSIX) and the run is recorded with status `timeout`. The matrix
  continues.
- After the host exits, `summary.txt` is preferred; if it is missing or has no
  summary fields, the harness extracts the last `--- session summary ---`
  block from `stdout.log`. A sanitized copy is written to `summary.txt` in the
  run directory in both cases. Missing summaries, nonzero exits, spawn
  failures, and timeouts are recorded as row statuses/errors instead of
  aborting the matrix.
- Raw host media dumps written by `--dump` (`video.h264`/`.hevc`,
  `audio_opus.bin`, etc.) are deleted after each run by default to avoid
  accumulating personal captures. Pass `--keep-media` to keep them locally
  (never commit them). When phone sampling or host sampling is enabled,
  `<run_dir>/phone_battery.csv` and/or `<run_dir>/host_resources.csv` are
  written and preserved even without `--keep-media` (they contain no personal
  data).
- Optional phone sampling (`phone_sampling.enabled=true`): all runs, including
  warm-ups, are sampled. Before the host starts, the harness runs one
  `adb [-s SERIAL] shell dumpsys battery` sample; during the host process a
  background daemon thread polls every `interval_seconds` relative to host
  start; after host exit the thread is stopped (Event wait plus join with
  timeout, terminating a slow in-flight ADB call) and one final sample is
  taken. Each ADB invocation has a 5 s timeout. Missing ADB, non-zero exits,
  timeouts, and unparseable output are recorded as per-sample `error` text and
  aggregated into `phone_sampler_error`; they never abort the run or matrix,
  and missing battery/temperature values stay null/blank. The serial value is
  scrubbed from stored errors/text as `[REDACTED]` (even with `--include-peer`).
- Optional host sampling (`host_sampling.enabled=true`): all runs, including
  warm-ups, are sampled. Immediately after the host process is spawned, a
  background daemon thread (`host-sampler`) takes one sample of the root PID
  plus live descendants (best-effort process tree), then samples every
  `interval_seconds` while the host runs. When the host exits or times out (the
  process tree is killed first on timeout), the thread is stopped and joined
  via `threading.Event`. On spawn failure no sampler starts; the row records
  `host_sample_count=0` and a `host_sampler_error` note. Per-sample failures are
  written to `<run_dir>/host_resources.csv` (`error` column) and aggregated into
  `host_sampler_error`; they never abort the run or matrix, and unavailable
  metrics stay null/blank. There is no post-exit sample; a short run with only
  the initial sample reports RSS but null CPU percentages/CPU time.
  Cargo-wrapped commands also set `host_sampler_warning`.
- Runs execute in config order. Measured + warm-up rows are appended to
  `runs.jsonl` immediately as each run finishes (partial progress survives
  interruption), and the remaining aggregate files are written at session end.
- There is no automatic resume/skip-existing yet; each invocation creates a
  new timestamped session directory (with `-01`, `-02`, ... suffix if a
  directory with the same timestamp already exists).

Statuses:

| Status | Meaning |
|---|---|
| `ok` | Exit code 0, parseable summary, `stop_reason` is not `error`. |
| `failed` | Spawn failure, nonzero exit code, or host reported `stop_reason=error`. Counters are still populated when a summary exists. |
| `missing_summary` | Exit code 0 but neither `summary.txt` nor stdout yielded a parseable summary. |
| `timeout` | Safety timeout elapsed; process tree killed. |

Exit code of `bench.py` is 0 when the matrix completes (even if individual runs
failed; inspect `status`/`error` columns), and 2 for fatal configuration/CLI
errors. Progress lines are printed to stdout during a real run.

## Outputs

Per session directory:

| File | Contents |
|---|---|
| `runs.jsonl` | One JSON object per run (warm-up + measured), written incrementally. |
| `runs.json` | JSON array of the same run rows. |
| `runs.csv` | Same rows flattened for spreadsheets. Booleans use `true`/`false`; `tags` is `;`-joined; metadata flattened as `meta_<key>` (nested dicts as `meta_parent_child`) and `case_meta_<key>`; `peer_name` column exists only with `--include-peer` when present. Latency columns are a stable block (`profile_latency`, `latency_enabled`, `latency_frames`, `latency_epochs`, `latency_<stage>_n`, `latency_<stage>_{p50,p95,p99,mean,max}`, and the `latency_*_ms` startup keys), blank when null/absent/disabled. Phone sampling columns are stable (`phone_sampling_enabled`, `phone_battery_start_pct`, `phone_battery_end_pct`, `phone_battery_delta_pct`, `phone_battery_trend_pct_per_min`, `phone_temp_start_c`, `phone_temp_end_c`, `phone_temp_delta_c`, `phone_temp_max_c`, `phone_sample_count`, `phone_sampler_error`); host sampling columns are stable (`host_sampling_enabled`, `host_cpu_pct_mean`, `host_cpu_pct_max`, `host_cpu_time_total_s`, `host_rss_mb_mean`, `host_rss_mb_peak`, `host_sample_count`, `host_sampler_warning`, `host_sampler_error`); all blank when null/disabled. |
| `metadata.json` | Session metadata: `harness_version`, `started_utc`, `finished_utc`, `platform` (OS fields only; hostname omitted), `python_version`, `python_implementation`, `git_commit`, `git_dirty`, `include_peer`, `keep_media`, `phone_sampling` (`enabled`, `interval_seconds`; never the serial value), `host_sampling` (`enabled`, `interval_seconds` only), `profile_latency` (top-level configured boolean), `config_file_name`, `filters`, `out_override`, `config_snapshot` (normalized config including top-level and per-case `profile_latency`), and `counts` (cases/runs/status totals). |
| `summary.md` | Brief per-case aggregate of measured runs (warm-ups discarded): runs, median/mean `fps_decoded`, median `frame_drop_pct`, total decode errors (`video_decode_errors + audio_decode_errors`), optional phone battery delta/trend and max-temperature medians when any row has phone sampling enabled, optional host CPU mean/max percent and peak RSS medians when any row has host sampling enabled (plus any `host_sampler_warning`), optional host-side latency p95 medians (`latency_rx_to_decode_p95` / `latency_rx_to_publish_p95`, explicitly labelled host-side only) when any row has latency data, status summary; plus header metadata/status totals. |
| `<case>/<run>/stdout.log`, `stderr.log` | Sanitized raw host logs. |
| `<case>/<run>/summary.txt` | Sanitized host summary copy (or stdout fallback block). Raw media files are removed unless `--keep-media`. |
| `<case>/<run>/phone_battery.csv` | Present only when phone sampling was enabled for the run: one row per ADB sample (including failed samples) with columns `timestamp_utc`, `elapsed_seconds`, `level_pct`, `temperature_c`, `status`, `ac_powered`, `usb_powered`, `wireless_powered`, `voltage_mv`, `error` (blank when none). Preserved even when raw media is discarded. |
| `<case>/<run>/host_resources.csv` | Present only when host sampling was enabled for the run: one row per process-tree sample (including failed samples) with columns `timestamp_utc`, `elapsed_seconds`, `cpu_pct`, `rss_mb`, `process_count`, `error` (blank when none). Preserved even when raw media is discarded. |

### Row fields

Every row includes harness/case/run identity and factors (`case_name`,
`case_order`, `run_label`, `run_index`, `run_order`, `warmup`,
`started_utc`, `finished_utc`, `elapsed_seconds`,
`requested_duration_seconds`, `exit_code`, `status`, `error`,
`summary_source`, `connect`, `codec`, `width`, `height`, `fps`, `audio`,
`video_sink`, `video_decoder`, `decoder`, `audio_output`, `profile_latency`,
`tags`, `metadata`, `case_metadata`), parsed host counters, derived metrics,
host-side latency fields (`latency_enabled`, `latency_frames`,
`latency_epochs`, `latency_<stage>_n`, `latency_<stage>_p50/p95/p99/mean/max`,
and the `latency_*_ms` startup keys), optional host/audio fields when present,
phone sampling fields (`phone_sampling_enabled` plus the `PHONE_METRIC_KEYS`:
`phone_battery_start_pct`, `phone_battery_end_pct`,
`phone_battery_delta_pct`, `phone_battery_trend_pct_per_min`,
`phone_temp_start_c`, `phone_temp_end_c`, `phone_temp_delta_c`,
`phone_temp_max_c`, `phone_sample_count`, `phone_sampler_error`), and host
sampling fields (`host_sampling_enabled` plus the `HOST_METRIC_KEYS`:
`host_cpu_pct_mean`, `host_cpu_pct_max`, `host_cpu_time_total_s`,
`host_rss_mb_mean`, `host_rss_mb_peak`, `host_sample_count`,
`host_sampler_warning`, `host_sampler_error`). Phone, host sampling, and
latency metrics are always present in JSON rows (null when
disabled/missing/absent) and have stable CSV columns (blank when null).
`profile_latency` is the requested per-case boolean (not from the summary).

Selected summary mapping (host `summary.txt`):

- `selected_format`, `stop_reason`, `rx_frames`, `rx_bytes`
- `rx:` line → `video_rx`, `video_config_rx`, `audio_rx`, `control_rx`,
  `unknown_rx`
- `tx:` line → `tx_sent_frames`, `tx_sent_bytes`, `acks_sent`,
  `challenge_replies`, `tx_error`
- `video:` line → `video_processed`, `video_decoded`, `video_skipped`,
  `video_dropped_acks`, `video_epoch_resets`, `video_decode_errors`
- `queue:` line → `queue_max_bytes`, `queue_dropped_frames`,
  `queue_overflow_events`
- `video_sink:` line → `video_sink_name`, `video_published`,
  `video_dropped_sink`, `video_publish_errors`, `video_sink_resizes`
- `audio:` line → `audio_processed`, `audio_decoded`, `audio_samples`,
  `audio_bytes`, `audio_dropped`, `audio_decode_errors`
- `audio_output:` line → `audio_output_device`, `audio_output_format`,
  `audio_output_rate`, `audio_output_channels`, `audio_output_frames`,
  `audio_output_audio_frames`, `audio_output_prefill_frames`,
  `audio_output_underruns`, `audio_output_trimmed_samples`,
  `audio_output_trims`, `audio_output_queue_pushed`,
  `audio_output_queue_dropped`, `audio_output_stream_errors`,
  `audio_output_stream_error` (JSON includes these keys only when the host
  emitted an `audio_output` line; CSV has stable columns, blank when absent)
- `latency:` line → `latency_enabled`, `latency_frames`, `latency_epochs`
  (integers; emitted only when host profiling was enabled)
- `latency_<stage>:` lines for `rx_to_enqueue`, `queue_wait`, `worker_prep`,
  `decode`, `decode_to_handoff`, `sink_wait`, `publish`, `rx_to_decode`,
  `rx_to_publish` → `latency_<stage>_n` (integer) and
  `latency_<stage>_p50`, `latency_<stage>_p95`, `latency_<stage>_p99`,
  `latency_<stage>_mean`, `latency_<stage>_max` (floats, milliseconds); host
  omits zero-sample stages
- `latency_startup:` line → optional floats (ms): `latency_connect_to_first_rx_ms`,
  `latency_handshake_to_first_rx_ms`,
  `latency_connect_to_first_decode_ms`,
  `latency_handshake_to_first_decode_ms`,
  `latency_connect_to_first_publish_ms`,
  `latency_handshake_to_first_publish_ms` (only the subset present in the
  summary; an empty line emits nothing)
- `selected_width`, `selected_height`, `selected_fps`, `selected_codec`,
  `selected_audio_enable` are parsed from `selected_format` (negotiated
  values, separate from requested case factors)
- `phone_battery_last` is parsed as an integer percent when present. It is the
  **host-derived** last battery echo from the session summary and is distinct
  from the ADB-sampled `phone_battery_*` / `phone_temp_*` row metrics.

Required counter keys are present with `null` when no summary was produced.
All `latency_*` keys are present in JSON rows as `null` (and blank CSV cells)
when disabled, absent from the summary, or when the summary is missing;
`parse_summary` itself only returns latency keys present in the summary text,
and malformed numeric tokens are kept as raw strings. `audio_output_*` keys are
omitted from JSON when absent. Phone and host sampling row fields are always
present in JSON (`null` when disabled/missing).

### Derived metric definitions

`elapsed_seconds` is harness wall-clock time around the whole host invocation
(process start, connect/session, shutdown), rounded to 4 decimals; it is
intentionally conservative and includes connection setup overhead. All derived
metrics are rounded to 4 decimals. A percentage with a zero denominator is
`null` rather than a misleading `0`.

| Column | Formula | Notes |
|---|---|---|
| `fps_decoded` | `video_decoded / elapsed_seconds` | Achieved decoded frame rate against full host wall time. |
| `fps_published` | `video_published / elapsed_seconds` | Achieved sink-published frame rate (0 when `--video-sink none`, since nothing is published). |
| `frame_drop_pct` | `video_skipped / video_processed * 100` | Decoder-side skipped/processed; `null` if processed is 0 or missing. |
| `sink_drop_pct` | `video_dropped_sink / video_decoded * 100` | Dropped at decoded-frame sink queue relative to decoded frames; `null` if decoded is 0 or missing. |
| `decode_error_pct` | `video_decode_errors / video_processed * 100` | Video decode errors relative to processed frames; `null` if processed is 0 or missing. |
| `bitrate_kbps` | `rx_bytes * 8 / elapsed_seconds / 1000` | Received goodput in kilobits per second (1 kbit = 1000 bits). |

Optional phone sampling fields (from `adb shell dumpsys battery` samples):

| Column | Formula / source | Notes |
|---|---|---|
| `phone_sampling_enabled` | Config `phone_sampling.enabled` for the run. | `false` disables sampling and leaves the other fields null/blank. |
| `phone_battery_start_pct` | First sample with a parseable `level` (integer percent). | `null` if no valid battery sample. |
| `phone_battery_end_pct` | Last sample with a parseable `level` (integer percent). | Uses sample order: pre-start, periodic, post-exit. |
| `phone_battery_delta_pct` | `phone_battery_end_pct - phone_battery_start_pct` | Percentage points; **negative while discharging**. Battery `level` is coarse integer percent. |
| `phone_battery_trend_pct_per_min` | `phone_battery_delta_pct / (elapsed_seconds / 60)` | `null` when `elapsed_seconds < 60` or either endpoint/delta is missing. Linear endpoint approximation, not a fitted slope; elapsed is whole host wall time. |
| `phone_temp_start_c`, `phone_temp_end_c` | First/last parseable `temperature` (raw tenths of °C ÷ 10, rounded to 0.1). | Battery temperature from `dumpsys battery`, **not SoC/skin/ambient temperature**. |
| `phone_temp_delta_c` | `phone_temp_end_c - phone_temp_start_c` | Rounded to 4 decimals; `null` if either endpoint missing. |
| `phone_temp_max_c` | Maximum parseable `temperature_c` across samples. | `null` if no valid temperature sample. |
| `phone_sample_count` | Number of rows in the run's `phone_battery.csv` (including error rows). | `null` when phone sampling is disabled; `0` only if enabled but no sample attempt was recorded. |
| `phone_sampler_error` | Unique sanitized sample errors joined with `"; "`, or `null`. | Non-fatal ADB/parse failures; serial values are redacted to `[REDACTED]`. |

Per-run `phone_battery.csv` columns: `timestamp_utc` (ISO-8601 UTC with `Z`),
`elapsed_seconds` (monotonic offset relative to host start; pre-start sample is
`0.0`, final post-exit sample matches the run's host `elapsed_seconds`),
`level_pct`, `temperature_c`, `status` (Android `BatteryManager` status int),
`ac_powered`, `usb_powered`, `wireless_powered`, `voltage_mv`, and `error`
(blank when none). The parser handles CRLF output and also parses `present`.
The ADB command is `adb [-s SERIAL] shell dumpsys battery` with a 5 s timeout;
polling is best effort (each poll's ADB runtime adds to the effective spacing).
ADB failures or missing `adb` never abort the run/matrix; error text is stored
in `error` / `phone_sampler_error` and unavailable metrics stay null/blank.
Operators must separately record screen state and charging state (e.g., in
`metadata`) because `dumpsys battery` alone does not describe test conditions.

Optional host sampling fields (from process-tree CPU/RSS samples):

| Column | Formula / source | Notes |
|---|---|---|
| `host_sampling_enabled` | Config `host_sampling.enabled` for the run. | `false` disables sampling and leaves the other fields null/blank. |
| `host_cpu_pct_mean` | Arithmetic mean of per-sample `cpu_pct` values (samples with a CPU-time delta). | `cpu_pct = max(cpu_time_now - cpu_time_prev, 0) / (elapsed_now - elapsed_prev) * 100` between consecutive successful samples across the sampled process tree. **100 = one logical core fully used**; CPU time is kernel + user across all threads, so multicore/threaded processes may exceed 100. `null` when fewer than two successful CPU samples exist. |
| `host_cpu_pct_max` | Maximum per-sample `cpu_pct`. | Same per-core `100` (and >100 possible) semantics; `null` when fewer than two successful CPU samples. |
| `host_cpu_time_total_s` | Sum of positive process-tree CPU-time deltas between consecutive successful samples (`max(cpu_now - cpu_prev, 0)` summed over pairs). | Approximate CPU seconds consumed in the sampled window, not a kernel accounting audit: includes user+kernel time across all threads present in the tree; CPU of short-lived child processes that appear and exit between samples can be missed, and process-tree membership changes clamp to zero. `null` when fewer than two successful CPU samples exist. |
| `host_rss_mb_mean` | Arithmetic mean of per-sample summed tree RSS in MiB (`1024^2` bytes); Windows `WorkingSetSize`, POSIX `/proc/<pid>/statm` resident pages × page size. | Resident memory / working set, **not** private bytes, commit charge, or peak working set; shared pages are counted in each process and may be double-counted across the tree. `null` if no valid RSS sample. |
| `host_rss_mb_peak` | Maximum per-sample summed tree RSS in MiB. | Same resident-vs-private caveat; `null` if no valid RSS sample. |
| `host_sample_count` | Number of rows in the run's `host_resources.csv` (including error rows). | `null` when host sampling is disabled; `0` only if enabled but no sample attempt was recorded (for example a host spawn failure). |
| `host_sampler_warning` | `host_cmd launches cargo; ...` when the first `host_cmd` token is `cargo`/`cargo.exe`, else `null`. | Warning only; sampling still runs. Prebuild the host binary for accurate process-tree metrics. |
| `host_sampler_error` | Unique sanitized sample errors (plus spawn/CSV-write errors) joined with `"; "`, or `null`. | Non-fatal sampler/platform failures; passcode patterns, peer names, and ADB serial values are redacted to `[REDACTED]`. Unavailable metrics stay null. |

Per-run `host_resources.csv` columns: `timestamp_utc` (ISO-8601 UTC with `Z`),
`elapsed_seconds` (monotonic offset relative to host start `t0`; immediate
post-spawn sample is near `0.0`), `cpu_pct` (blank on the first sample or when
no CPU delta is available; same per-core-100 formula as the row mean/max),
`rss_mb` (MiB, resident/working set summed over the sampled tree),
`process_count` (live processes successfully included in that sample), and
`error` (blank when none). The sampler takes one sample immediately after spawn
and then every `interval_seconds`; there is no post-exit final sample. Sampling
overhead is one daemon-thread wakeup per interval plus OS process-tree queries
(a Toolhelp32 snapshot/`OpenProcess` loop on Windows; a `/proc` scan on POSIX),
and is not subtracted from measured host CPU; choose a reasonable interval
(default `1.0 s`, minimum `0.1 s`) and keep it consistent across comparisons.
On Windows the path is validated with kernel32/psapi; the POSIX `/proc` path is
implemented for Linux-like systems and degrades gracefully (recording
`host_sampler_error`, null metrics) where `/proc` or the platform backend is
unavailable (for example macOS).

Host-side latency fields (`latency_*`) come from `--profile-latency` summary
lines; they use milliseconds (except integer `_n`/enabled/frames/epochs) and
are documented with stages and caveats in
[Latency profiling](#latency-profiling-optional). `profile_latency` is the
requested per-case boolean.

`requested_duration_seconds` is the `--seconds` value for that run
(`warmup_seconds` for warm-ups, `duration_seconds` for measured runs). The host
summary's `rx_frames`/`rx_bytes` and all counters are copied through verbatim
from `RunSummary` (see `crates/host/src/session.rs::format_summary`).

## Mapping to the paper evaluation plan

The evaluation plan's section 5 maps existing telemetry (`HostStats`, `TxStats`,
`QueueStats`, `RunSummary`) and lists instrumentation still to build. This
harness implements the first item (matrix runner + one CSV/JSON row per run with
`RunSummary` fields copied automatically, no manual transcription) and the
run-level throughput/loss/audio metrics for RQ2/RQ4:

- Example `matrix.example.json`: Tier A H.264 1280x720@30 decode-only
  (`--video-sink none`) and 1920x1080@30 SHM, both using the loopback USB/ADB
  placeholder (`127.0.0.1:14699`); Tier B H.264 1920x1080@30 SHM over a Wi-Fi
  placeholder (`192.0.2.10:4699`, RFC 5737 TEST-NET-1 documentation address, not
  a real LAN host), with `repeats: 3` vs Tier A's 5. Defaults model the plan's
  1 warm-up × 30 s (discarded) + measured runs × 60 s, 16 planned runs for the
  example.
- Audio counters (`audio_rx`, `audio_decoded`, `audio_samples`, `audio_dropped`,
  `audio_decode_errors`, optional `audio_output_*`) are captured when audio is
  enabled in a config case.
- HEVC (`codec: 2`) is supported by the schema but not included in the example
  because availability depends on a registered Windows HEVC decoder MFT; add a
  case only when the MFT is actually present and report it honestly.
- `phone_sampling` (optional, default disabled): for each run, samples the
  phone's `dumpsys battery` before host start, periodically in a background
  daemon thread, and after host exit; records `phone_battery_*` and
  `phone_temp_*` row metrics plus per-run `phone_battery.csv`. This implements
  the phone-side battery/temperature part of plan §5 item 5 (level,
  temperature at fixed intervals, sanitized).
- `host_sampling` (optional, default disabled): for each run, samples the host
  root process plus live descendants in a background daemon thread (Windows
  kernel32/psapi; POSIX `/proc`), records `host_*` CPU/RSS row metrics plus
  per-run `host_resources.csv`, and warns when `host_cmd` launches cargo. This
  implements the host **CPU/RAM** part of plan §5 item 4 (process-tree CPU
  percent mean/max with 100 = one logical core, total sampled CPU seconds, RSS
  mean/peak).
- `profile_latency` (optional, default disabled): invokes the host with
  `--profile-latency` and parses `latency:`, `latency_<stage>:`, and
  `latency_startup:` summary lines into per-run host-side latency columns
  (`latency_<stage>_{n,p50,p95,p99,mean,max}` plus startup timings). This
  covers **host instrumentation + harness parser** for plan §5 items 2–3;
  cross-run latency statistics in `analyze.py` (medians/IQR across runs using
  each run's p50/p95/p99 as run-level observations, not pooling frame counts)
  and glass-to-glass measurement remain pending. `matrix.example.json` sets
  `"profile_latency": false` so existing example runs stay unchanged unless
  explicitly enabled.
- Remaining plan §5 items: host **GPU** utilization/video-engine counter
  capture (rest of item 4), filtered sender logcat capture (rest of item 5),
  glass-to-glass timer protocol (item 6), analysis/statistics tooling
  (item 7, including cross-run latency statistics for the new columns), and
  published-artifact sanitization tooling (item 8). Glass-to-glass
  user-perceived latency is not measured here; `fps_*` and `bitrate_kbps`
  use harness wall time, not frame PTS.
- Virtual-camera sink costs (MF vs DirectShow consumer paths) require
  registering/observing the external camera consumer; the host CLI exposes
  `--video-sink none|shm`, so this harness distinguishes decode-only (`none`)
  from SHM publishing (`shm`) and leaves MF/DS process-level comparison to a
  sink experiment harness.

## Privacy and sanitization rules

- **No passcodes**: config validation rejects any key containing `passcode`
  (including nested metadata/env) and `--passcode` in `extra_args`. The harness
  never passes a passcode to the host and never stores one. Logs and summaries
  are additionally scrubbed for `--passcode <value>` and `passcode=<value>`
  patterns to `[REDACTED]` in case a host or wrapper prints one.
- **Peer names excluded by default**: `peer_name` is not written to rows
  (JSON/CSV) and `peer_name=` lines are removed from stored `summary.txt` and
  logs; the literal peer-name value is replaced with `[REDACTED]` anywhere it
  appears in logs. `--include-peer` is the explicit opt-in and retains the
  peer name in rows, summaries, and logs (passcode scrubbing still applies).
- **UID values always redacted**: host logs can print `device "<name>" uid=<32 hex>`;
  `sanitize_text` replaces `uid=<32 hex>` and `peer_uid=<32 hex>` with
  `uid=[REDACTED]` / `peer_uid=[REDACTED]` in stored summaries and logs
  regardless of `--include-peer`, so discovery UIDs do not leak into artifacts.
- **No serials in config/artifacts**: `phone_sampling` rejects serial value
  keys and embedded `-s`/`--serial` adb arguments. The optional ADB serial is
  read at runtime only from the environment variable named by
  `phone_sampling.adb_serial_env`; it is never written to config snapshots,
  metadata, rows, or logs, and is scrubbed (`[REDACTED]`) from stored error
  text, logs, `phone_sampler_error`, and `phone_battery.csv` even when
  `--include-peer` is used. Leave the env var unset for ADB's default device.
  The same scrubbing is applied to `host_sampler_error` and
  `host_resources.csv` error text.
- **Raw media dumps discarded by default**: everything in a run directory
  besides `stdout.log`, `stderr.log`, `summary.txt`, and (when enabled)
  `phone_battery.csv` / `host_resources.csv` is deleted after the run unless
  `--keep-media` is passed. These telemetry CSV files contain battery/thermal
  or CPU/RSS samples only (no command lines, process names, or captures) and are
  preserved. If you use `--keep-media`, keep raw camera/audio dumps out of
  version control and shared artifacts.
- **Sanitized metadata**: keep `metadata` and `connect` values sanitized in
  configs that may be shared (the example has only placeholders). No real LAN
  IPs, device serials/UIDs, device names, passcodes, or personal captures in
  committed configs/results. `metadata.json` avoids collecting the hostname and
  absolute local paths.
- Local output under `tools/bench/results/` is gitignored. Review/sanitize any
  result set before publishing as a paper artifact.

## Limitations and follow-up

Current limitations of this initial harness:

1. **Host summary metrics, optional host-side latency profiling, and optional
   resource sampling only**: `profile_latency` provides host-side per-stage
   monotonic latency columns and startup timings when enabled, but not
   glass-to-glass user-perceived latency (phone capture/encode/network/consumer/
   display excluded), and host histogram percentiles are bucket-quantized
   (±~3.1% relative half-width for durations >= 16 ns). `analyze.py` does not
   yet compute cross-run statistics for the `latency_*` columns (they are
   carried in rows/CSV for follow-up). No host GPU utilization/video-engine
   counters are captured.
2. **Partial resource sampling**: optional host CPU/RAM sampling
   (`host_sampling`) covers best-effort process-tree CPU time (all threads,
   user+kernel) and resident working set only, not GPU counters, private/
   commit bytes, or peak-working-set maxima. Its `host_cpu_pct` uses 100 = one
   logical core fully used and can exceed 100 on multicore/threaded processes;
   short runs with fewer than two CPU samples have null CPU metrics; there is
   no post-exit final sample; cargo-wrapped commands need a prebuilt host binary
   for accurate metrics (warning recorded); sampling overhead is not
   subtracted; the Windows backend is validated and the POSIX `/proc` backend
   is implemented but cannot run on platforms without `/proc` (records
   `host_sampler_error`). Optional phone battery/temperature sampling via ADB
   `dumpsys battery` is available, but battery `level` is coarse integer
   percent, `temperature` is battery temperature (not SoC/skin temperature),
   screen/charging state must be recorded by the operator in `metadata`,
   `phone_battery_trend_pct_per_min` is null for runs shorter than 60 s, and
   sampling is best effort (poll spacing includes ADB command runtime; ADB
   failures/timeouts/missing adb are recorded per sample/row without aborting
   the matrix). With multiple connected devices, set `adb_serial_env` or ADB
   may fail/report its error instead of guessing. Filtered sender logcat is not
   collected yet.
3. **No scripted Tier C soak/recovery events** (Wi-Fi interruption, mid-stream
   `0x0b`, camera switch, multicast-blocked discovery) or randomized cell order
   (runs execute in config order; record deviations in metadata).
4. **No resume/skip-existing**: rerunning resumes nothing; partial `runs.jsonl`
   is preserved if interrupted, but a new timestamped directory is used on each
   invocation.
5. **No built-in statistics**: `summary.md` shows only simple median/mean/
   drop/error/status aggregates over measured `ok` runs plus optional host-side
   latency p95 medians when profile data is present; confidence intervals,
   paired tests, effect sizes, cross-run latency distributions, and figures
   belong in the analysis phase.
6. **Sink scope**: only `--video-sink none|shm` host flags; MF/DirectShow
   consumer orchestration and external baseline runs need separate scripts.
7. **Audio device and HEVC conditions** depend on the host machine; if a device
   or decoder is unavailable the host summary/status reflects it and the matrix
   should report the reduced conditions rather than faking them.
8. **Warm-up/order**: warm-ups are discarded by flag and excluded from
   `summary.md` aggregates (and excluded by `analyze.py` unless
   `--include-warmup`), but `runs.csv`/`runs.json` retain them for audit and
   latency profiling still runs on warm-up sessions when enabled.

Next-phase items (from plan §5):

- Host profiling already exists and the harness invokes/parses it
  (`profile_latency`, producing per-run latency columns). Next: extend
  `analyze.py` to compute cross-run latency percentiles/medians/IQR across runs
  (using each run's p50/p95/p99 as run-level observations, not pooling `n` as
  independent frame samples), and address glass-to-glass measurement.
- Capture host GPU utilization/video-engine counters (e.g., Windows GPU
  counters/ETW/PresentMon or GPU-Z) with a fixed sampling interval and document
  methodology/overhead; host CPU/RAM process-tree sampling is already available
  via `host_sampling`. Add filtered sender logcat collection with sanitization,
  and extend phone sampling only if logcat/finer battery counters
  (mAh/charge counter) are needed.
- Implement glass-to-glass timer protocol with documented uncertainty, PSNR/
  SSIM/VMAF capture protocol on a synthetic test chart, scripted soak/recovery
  scenarios, randomized block ordering, resume support, and analysis notebook.
