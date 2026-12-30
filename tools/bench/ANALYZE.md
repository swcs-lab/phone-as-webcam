# Benchmark session analysis (`analyze.py`)

`tools/bench/analyze.py` is a reproducible, standard-library-only analysis
script for a `bench.py` session directory. It reads run-level rows and writes
human-readable tables, a tidy CSV, and optional exploratory pairwise
comparisons. It never edits the input session files. Validated on Python 3.13;
it uses only the standard library.

Related files:

- `tools/bench/bench.py` - harness that produces session directories.
- `tools/bench/README.md` - harness outputs and metric definitions.
- `tools/bench/ANALYZE.md` - this document.
- `tools/bench/tests/test_analyze.py` - unit and CLI tests.

## Usage

Run from the repository root:

```powershell
# Analyze one session directory (default metrics; writes <session>/analysis/)
python tools/bench/analyze.py tools/bench/results/<session_dir>

# Explicit output directory and metric subset
python tools/bench/analyze.py <session_dir> --out-dir D:\tmp\paw-analysis `
  --metrics fps_decoded,frame_drop_pct,sink_drop_pct --bootstrap 2000 --seed 20261228

# Include every row (warm-up and non-ok) in metric summaries
python tools/bench/analyze.py <session_dir> --include-warmup --include-failed

# Exploratory comparisons: all case pairs for one metric
python tools/bench/analyze.py <session_dir> --compare-metric fps_decoded

# Exploratory comparison: one explicit case pair
python tools/bench/analyze.py <session_dir> --compare-metric fps_decoded `
  --compare tierA_h264_720p30_none tierA_h264_720p30_shm

# Write only one table type (comparisons.md is still written when requested)
python tools/bench/analyze.py <session_dir> --format csv
python tools/bench/analyze.py <session_dir> --format md

# All bench tests (existing harness tests + analysis tests)
python -m unittest discover -s tools/bench/tests -v
```

### CLI options

| Option | Default | Behavior |
|---|---|---|
| `SESSION_DIR` | required | Session directory containing `runs.json`, `runs.jsonl`, or `runs.csv`. |
| `--out-dir DIR` | `<session_dir>/analysis/` | Output directory; created if missing. Overwriting existing analysis outputs is allowed; input files are never touched. |
| `--metrics M1,M2,...` | `fps_decoded,fps_published,frame_drop_pct,sink_drop_pct,decode_error_pct,bitrate_kbps,elapsed_seconds` | Comma-separated metric columns; any numeric column present in the rows can be requested (for example future latency percentile columns). |
| `--include-warmup` | off | Include warm-up rows in summaries. Default excludes them because warm-ups are discarded and usually non-stationary. |
| `--include-failed` | off | Include non-`ok` rows in metric summaries. Default uses `status == "ok"` rows only; non-`ok` rows are always reported in the status summary. |
| `--bootstrap N` | `2000` | Bootstrap resamples for 95% CIs; must be >= 1. |
| `--seed SEED` | `20261228` | Base seed for deterministic bootstrap resampling. |
| `--compare-metric METRIC` | none | Run exploratory pairwise comparisons for all case pairs on this metric and write `comparisons.md`. |
| `--compare CASE_A CASE_B` | none | With `--compare-metric`, restrict comparisons to this explicit case pair (distinct, existing case names). |
| `--format md\|csv\|both` | `both` | Which analysis tables to write (`analysis-summary.md`, `analysis.csv`, or both). |

Exit code is `0` on success and `2` for missing/invalid session data or
invalid options (message on stderr). Never run with `--compare` without
`--compare-metric`; the error is explicit.

## Input loading and row filtering

Input precedence: `runs.json` (preferred) -> `runs.jsonl` -> `runs.csv`. A
missing session directory, missing run files, empty run data, malformed JSON,
or a row without a non-empty `case_name` is a clear fatal error (exit 2).
`metadata.json` is read for report context when present; malformed metadata is
noted and ignored rather than failing the analysis. `runs.csv` is parsed as
flattened strings (for example `warmup` is `true`/`false`); blank or
non-finite metric cells are treated as missing.

Row handling:

- Warm-up rows are identified by the `warmup` field (`true` in JSON, `"false"`/
  `"true"` in CSV) and excluded unless `--include-warmup`.
- `n_total`, `n_ok`, and `n_failed_other` count selected rows per case
  (`n_failed_other = n_total - n_ok`, including `failed`, `missing_summary`,
  `timeout`, or any status other than `ok`).
- Default metric rows are selected rows with `status == "ok"`. With
  `--include-failed`, all selected rows are included in metric summaries.
- Failures (non-`ok` selected rows) are always listed separately in the status
  summary, including `run_label`, `run_order`, `status`, and `error`.
- Missing, null, blank, or non-finite values are skipped per metric and
  counted (`n_missing` in the Markdown tables; not imputed). There is no
  column for `n_missing` in `analysis.csv` to keep the requested tidy schema;
  the count is in the Markdown report.

If no measured rows remain after the warm-up filter (for example a partial
session containing only warm-ups), analysis fails with a clear error suggesting
`--include-warmup`. If selected rows exist but none are `ok` (default), outputs
are still written with `n=0` / `n/a` and a warning.

## Statistical definitions

All aggregation is over **runs** (rows), not frames or packets.

### Per-case descriptive statistics

For each case and metric with finite values `x_1..x_n`:

- **Quantiles** (`median`, `Q1`, `Q3`): linear interpolation at position
  `p * (n - 1)` over sorted values (R type 7 / numpy `percentile` default).
  `median` is `p = 0.5`, `Q1` is `p = 0.25`, `Q3` is `p = 0.75`.
- **IQR** = `Q3 - Q1`.
- **Mean** = arithmetic mean.
- **SD** = sample standard deviation, `sqrt(sum((x_i - mean)^2) / (n - 1))`.
- **Min / max** = sorted endpoints.
- **95% bootstrap CIs** for the median and mean: percentile bootstrap over runs.
  Resample `n` values with replacement `B = --bootstrap` times, recompute the
  median (and mean) each time, and take the 2.5th and 97.5th percentiles of
  the bootstrap estimates using the same linear-interpolation rule.
- **Small n**: for `n < 2`, SD and all bootstrap CIs are `null` (blank in CSV,
  `n/a` in Markdown). For `n = 1`, median/Q1/Q3/IQR/mean/min/max are defined
  and `SD`/CIs are null. For `n = 2`, SD and CIs are computed but are highly
  unstable; the report warns. `n = 0` yields all statistics `null`.

Determinism: the bootstrap RNG seed for each `(case_name, metric)` pair is the
first 64 bits of
`SHA-256(f"{base_seed}\0{case_name}\0{metric}")`, passed to
`random.Random`. Therefore the same inputs, seed, B, and Python version produce
byte-identical CSV/Markdown outputs regardless of case or metric iteration
order. The bootstrap is deterministic but still an approximation; it is not
BCa, studentized, or bias-corrected.

### Pairwise comparisons (`--compare-metric` / `--compare`)

Comparisons are optional and **exploratory**. They are computed after the same
row/status filtering as the summaries. Tested pairs require at least
`n >= 3` finite values in both cases; pairs failing that threshold are listed
as skipped with the reason and are **not** included in the multiple-comparison
family.

- **Mann-Whitney U** (two-sided, independent samples, no scipy, normal
  approximation):
  - Combine samples, sort, assign average ranks to ties; with
    `R_A = sum of ranks for A`,
    `U_A = R_A - n_A(n_A + 1)/2` and `U_B = n_A n_B - U_A`.
  - `U_A` counts `(A > B)` pairs plus half of tied pairs; smaller `U_A` means
    A tends to be lower than B.
  - Normal approximation: `mu_U = n_A n_B / 2`;
    tie-corrected variance
    `Var(U) = (n_A n_B / 12) * ((N + 1) - sum(t^3 - t) / (N(N - 1)))`
    where `N = n_A + n_B` and `t` are tie-group sizes.
  - Continuity correction (0.5):
    `z = max(|U_A - mu_U| - 0.5, 0) / sqrt(Var(U))`.
  - Two-sided `p = 2 * (1 - Phi(z)) = erfc(z / sqrt(2))`, capped at 1.
    If variance is 0 (for example all values identical), `p = 1`.
  - No exact small-sample distribution tables are used; p-values are
    approximate and unreliable for small n (including the `n >= 3` minimum).
- **Cliff's delta** for A vs B:
  `(count(A > B) - count(A < B)) / (n_A * n_B)`, ties contribute 0.
  Range `[-1, 1]`; positive means A tends to be larger than B. It equals
  `2 * U_A / (n_A * n_B) - 1`.
- **Holm-Bonferroni adjustment** across the tested pairs only (m tested
  pairs, raw p sorted ascending `p_(1)..p_(m)`):
  `p_adj_(i) = max_{j <= i} min(1, (m - j + 1) * p_(j))`, returned in the
  original pair order; significant at `alpha = 0.05` when
  `p_Holm <= 0.05`. Skipped pairs do not enter the family. If no pairs are
  eligible, `comparisons.md` still says no pairs met the threshold and lists
  skipped pairs.

All case pairs are generated in first-seen case order (`i < j`). Explicit
`--compare CASE_A CASE_B` keeps the given A/B order, so the sign of Cliff's
delta follows that order.

## Outputs

All outputs go to `--out-dir` (default `<session_dir>/analysis/`). Input files
are never modified.

### `analysis-summary.md`

Human-readable report with:

- session metadata and source row count;
- status summary table per case (`n_total`, `n_ok`, `n_failed_other`, warm-up
  rows present in session, per-status counts);
- failures table (non-`ok` selected rows with run label, order, status, error);
- one metric summary table per requested metric with `n`, `missing`, median,
  Q1, Q3, IQR, mean, SD, min, max, 95% CI median, 95% CI mean;
- method notes (quantiles, SD, bootstrap, deterministic seed, filters/missing
  handling);
- warnings and interpretation: pseudo-replication (frame-level counts are not
  independent), small n, zero values, missing counts, non-normal/bootstrap
  limitations, failures excluded or included, fixed/sequential run order and
  unpaired comparisons, warm-up inclusion if requested, exploratory comparison
  caveat.

### `analysis.csv`

Tidy table, one row per `(case_name, metric)` in case order and requested
metric order, with exact columns:

```text
case_name,metric,n,median,q1,q3,iqr,mean,sd,min,max,ci95_median_low,ci95_median_high,ci95_mean_low,ci95_mean_high
```

Floats are written with 6 decimal places; `null`/undefined values are empty
cells. `n` is an integer count of finite values. Missing-count per case/metric
is in the Markdown report, not this CSV.

### `comparisons.md` (only when comparison requested)

Sections:

- header: metric, scope (all pairs or explicit pair), row filters and
  eligibility threshold, test/effect-size/multiple-comparison definitions,
  exploratory caveat;
- tested-pairs table: `Case A`, `Case B`, `n_A`, `n_B`, `median_A`,
  `median_B`, `U_A`, `Cliff's delta`, raw p, Holm p, significant (alpha=0.05);
- skipped-pairs table with counts and reason.

`comparisons.md` is written whenever `--compare-metric` is supplied, even if
`--format` is `csv` or `md`.

## Caveats and limitations

- **Run-level unit of analysis:** rows are runs; frames, packets, or audio
  samples inside a run are not independent observations and must not be used
  as n. Aggregate frames to per-run summaries first (the harness already does
  this for fps/drop metrics; future latency metrics should also be aggregated
  to per-run percentiles before using this script).
- **Small n:** the plan's starting target (for example 5 runs x 60 s per cell,
  3 x 30 min soak) is small. `n < 5` warnings, `n < 2` `n/a`, and the minimal
  comparison threshold `n >= 3` are honesty guards, not guarantees of
  statistical power. SD and bootstrap CIs at n = 2-4 are fragile; show raw run
  values/distributions and treat p-values as approximate.
- **Bootstrap limitations:** percentile bootstrap CIs are distribution-free in
  assumption but discrete/wide with few runs, can under-cover, and are not
  bias-corrected or BCa. The fixed seed makes results reproducible, not more
  precise. Exact bootstrap CI values can also differ across Python versions
  because they depend on `random.Random`; use Python 3.13 when reproducing
  published outputs.
- **Non-normal distributions:** medians/IQR are preferred descriptives; means
  and SD are still reported for completeness. Do not infer normality,
  equivalence, or practical significance from overlapping/overlapping CIs.
- **Failures and missing values:** default metric summaries exclude non-`ok`
  rows; failures are listed separately so they are not hidden, but complete-
  case exclusion can bias results if failures are not missing at random.
  `--include-failed` includes partial/failed counters, which can also bias
  results. Missing metric values are skipped per metric, never imputed; counts
  are reported in Markdown.
- **Fixed run order / unpaired design:** the harness executes cases
  sequentially in config order and does not pair runs by block. Thermal drift,
  background load, and order effects can confound case comparisons. There is
  no paired-test mode here; Mann-Whitney U treats case samples as independent,
  which is exploratory even when cases share a device/network/host.
- **Exploratory p-values / multiple comparisons:** Holm-Bonferroni is applied
  only across tested pairs for the single `--compare-metric` request; it does
  not correct across multiple requested metrics or other analyses. P-values
  are approximate normal-approximation values, not exact small-sample tests.
  Report effect sizes (Cliff's delta), medians/IQR, raw distributions, and
  uncertainty; do not present p-values alone or make causal claims. This
  follows the plan's D10-D12 caution (benchmarking practice, rigorous
  repetition/confidence intervals, and practical statistical tests with effect
  sizes: Hoefler & Belli 2015; Kalibera & Jones 2013; Arcuri & Briand 2011).
- **Scope of metrics:** this script analyzes existing derived/harness columns;
  it does not add instrumentation, resource sampling, glass-to-glass latency,
  PSNR/SSIM/VMAF, or figures. Any numeric column available in the rows can be
  summarized with `--metrics` once the harness emits it.

## Mapping to paper plan section 7

The evaluation plan (`paper-candidate/benchmark-matrix-and-evaluation-plan.md`,
section 7 "Analysis and statistics") maps as follows:

| Plan section 7 requirement | Implementation here |
|---|---|
| Run is the independent experimental unit; frames inside a run are not independent | Aggregates per-run rows only; report warns against frame-level pseudo-replication. |
| Report median with IQR, mean +/- SD, 95% CI via bootstrap over runs; show distributions where useful | `analysis-summary.md` and `analysis.csv` report median/Q1/Q3/IQR, mean, sample SD, min/max, percentile bootstrap 95% CIs for median and mean; CSV supports external plotting/distribution figures (no plots generated here). |
| Comparisons: paired only when paired by block; otherwise appropriate non-parametric test; report effect size; correct multiple comparisons (Holm-Bonferroni) or pre-register primary outcomes | Unpaired two-sided Mann-Whitney U (rank-based, tie and continuity corrected, normal approximation), Cliff's delta effect size, Holm-Bonferroni adjustment; no paired mode because harness runs are not block-paired; documented as exploratory. |
| Latency: frame-level percentiles are descriptive; aggregate to per-run percentiles and compare runs | Same run-level pipeline can summarize per-run percentile columns via `--metrics`; no frame-level inference is done. |
| Sample size justified from pilot variability; state targets/deviations | Warns on small n (`n < 5`, `n < 2` n/a, comparison minimum n=3); does not enforce target sample sizes or compute power. |
| Pre-registration-like discipline; report all collected conditions including failures/aborted runs | Status summary always lists all statuses and every non-`ok` selected row; deterministic outputs; metadata captured; full raw rows retained for audit (script never edits inputs). |
| Figures: architecture, latency distributions, resource cost, soak time-series, recovery timelines; tables | Tables produced; CSV/Markdown are inputs for the remaining figures/analysis phase. |
| Threats (section 8): small n, multiple comparisons, pseudo-replication, order effects, missing/unverified parts | Explicit warnings for pseudo-replication, small n, non-normal/bootstrap limits, failures, fixed run order, and exploratory comparisons; unsupported metrics remain absent rather than fabricated. |

## Tests

`tools/bench/tests/test_analyze.py` uses `unittest` and the standard library
only. It covers known percentile/IQR/SD examples, n < 2 handling,
missing/null metrics, bootstrap determinism and derived seeds, known
Mann-Whitney/Cliff's delta/Holm-Bonferroni examples, row filtering
(`warmup`, `status`), status/failure reporting, `runs.jsonl` and `runs.csv`
fallback/parity, CLI end-to-end outputs and formats, deterministic output,
comparison tables/skip notes, and error exit codes.

```powershell
python -m unittest discover -s tools/bench/tests -v
```
