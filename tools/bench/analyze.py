#!/usr/bin/env python3
"""Reproducible statistical analysis for phone-as-webcam benchmark sessions.

Reads a session directory written by ``bench.py`` (``runs.json`` preferred,
falling back to ``runs.jsonl`` or ``runs.csv``), aggregates run-level metrics
per case, and writes:

* ``analysis-summary.md`` - status summary, per-case metric tables, method
  notes, and warnings;
* ``analysis.csv`` - tidy per-case/metric statistics table;
* ``comparisons.md`` - optional exploratory pairwise comparisons when
  ``--compare-metric`` / ``--compare`` is requested.

Standard library only; Python 3.13 (compatible with Python 3.10+).
Input session files are never modified.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import math
import random
import statistics
import sys
from dataclasses import dataclass, replace
from pathlib import Path
from typing import Any, Sequence

DEFAULT_METRICS = (
    "fps_decoded",
    "fps_published",
    "frame_drop_pct",
    "sink_drop_pct",
    "decode_error_pct",
    "bitrate_kbps",
    "elapsed_seconds",
)
DEFAULT_BOOTSTRAP_RESAMPLES = 2000
DEFAULT_SEED = 20261228
ALPHA = 0.05
MIN_COMPARE_N = 3

ANALYSIS_CSV_COLUMNS = [
    "case_name",
    "metric",
    "n",
    "median",
    "q1",
    "q3",
    "iqr",
    "mean",
    "sd",
    "min",
    "max",
    "ci95_median_low",
    "ci95_median_high",
    "ci95_mean_low",
    "ci95_mean_high",
]

STAT_KEYS = (
    "median",
    "q1",
    "q3",
    "iqr",
    "mean",
    "sd",
    "min",
    "max",
    "ci95_median_low",
    "ci95_median_high",
    "ci95_mean_low",
    "ci95_mean_high",
)


class AnalysisError(ValueError):
    """Raised for missing/invalid session data or invalid analysis options."""


# ---------------------------------------------------------------------------
# Data containers
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class MetricSummary:
    case_name: str
    metric: str
    n: int
    n_missing: int
    median: float | None
    q1: float | None
    q3: float | None
    iqr: float | None
    mean: float | None
    sd: float | None
    minimum: float | None
    maximum: float | None
    ci95_median_low: float | None
    ci95_median_high: float | None
    ci95_mean_low: float | None
    ci95_mean_high: float | None

    def as_stat_dict(self) -> dict[str, float | None]:
        return {
            "median": self.median,
            "q1": self.q1,
            "q3": self.q3,
            "iqr": self.iqr,
            "mean": self.mean,
            "sd": self.sd,
            "min": self.minimum,
            "max": self.maximum,
            "ci95_median_low": self.ci95_median_low,
            "ci95_median_high": self.ci95_median_high,
            "ci95_mean_low": self.ci95_mean_low,
            "ci95_mean_high": self.ci95_mean_high,
        }


@dataclass(frozen=True)
class CaseSummary:
    case_name: str
    n_total: int
    n_ok: int
    n_failed_other: int
    status_counts: dict[str, int]
    warmup_rows_present: int
    metrics: tuple[MetricSummary, ...]


@dataclass(frozen=True)
class FailureRecord:
    case_name: str
    run_label: str
    run_order: str
    status: str
    error: str


@dataclass(frozen=True)
class ComparisonResult:
    case_a: str
    case_b: str
    n_a: int
    n_b: int
    median_a: float
    median_b: float
    u_a: float
    cliff_delta: float
    p_raw: float
    p_holm: float | None = None
    significant: bool = False


@dataclass(frozen=True)
class SkippedPair:
    case_a: str
    case_b: str
    n_a: int
    n_b: int
    reason: str


@dataclass(frozen=True)
class ComparisonReport:
    metric: str
    scope: str
    tested: tuple[ComparisonResult, ...]
    skipped: tuple[SkippedPair, ...]
    alpha: float
    min_n: int


@dataclass(frozen=True)
class AnalysisResult:
    session_dir: Path
    out_dir: Path
    source: str
    metrics: tuple[str, ...]
    include_warmup: bool
    include_failed: bool
    bootstrap_resamples: int
    seed: int
    total_rows: int
    selected_rows: int
    excluded_warmup_rows: int
    status_totals: dict[str, int]
    failures: tuple[FailureRecord, ...]
    cases: tuple[CaseSummary, ...]
    metadata: dict[str, Any]
    metadata_note: str | None
    comparisons: ComparisonReport | None
    written_files: tuple[Path, ...]


# ---------------------------------------------------------------------------
# Loading input rows (read-only)
# ---------------------------------------------------------------------------


def _read_text(path: Path) -> str:
    with open(path, "r", encoding="utf-8-sig") as handle:
        return handle.read()


def _reject_json_constant(token: str) -> Any:
    raise ValueError(f"invalid JSON constant {token}")


def _validate_rows(data: Any, source: str) -> list[dict[str, Any]]:
    if not isinstance(data, list):
        raise AnalysisError(f"{source}: expected a JSON array of run objects")
    if not data:
        raise AnalysisError(f"{source}: contains no run rows")
    rows: list[dict[str, Any]] = []
    for index, item in enumerate(data, 1):
        if not isinstance(item, dict):
            raise AnalysisError(f"{source}: row {index} is not a JSON object")
        name = item.get("case_name")
        if not isinstance(name, str) or not name.strip():
            raise AnalysisError(f"{source}: row {index} is missing a non-empty case_name")
        rows.append(item)
    return rows


def _load_json_rows(path: Path) -> list[dict[str, Any]]:
    try:
        text = _read_text(path)
    except OSError as exc:
        raise AnalysisError(f"cannot read {path.name}: {exc}") from exc
    try:
        data = json.loads(text, parse_constant=_reject_json_constant)
    except (json.JSONDecodeError, ValueError) as exc:
        raise AnalysisError(f"invalid JSON in {path.name}: {exc}") from exc
    return _validate_rows(data, path.name)


def _load_jsonl_rows(path: Path) -> list[dict[str, Any]]:
    try:
        text = _read_text(path)
    except OSError as exc:
        raise AnalysisError(f"cannot read {path.name}: {exc}") from exc
    rows: list[dict[str, Any]] = []
    for line_number, line in enumerate(text.splitlines(), 1):
        if not line.strip():
            continue
        try:
            item = json.loads(line, parse_constant=_reject_json_constant)
        except (json.JSONDecodeError, ValueError) as exc:
            raise AnalysisError(
                f"invalid JSON in {path.name} line {line_number}: {exc}"
            ) from exc
        if not isinstance(item, dict):
            raise AnalysisError(f"{path.name}: line {line_number} is not a JSON object")
        rows.append(item)
    if not rows:
        raise AnalysisError(f"{path.name}: contains no run rows")
    return _validate_rows(rows, path.name)


def _load_csv_rows(path: Path) -> list[dict[str, Any]]:
    try:
        with open(path, "r", encoding="utf-8-sig", newline="") as handle:
            reader = csv.DictReader(handle)
            fieldnames = reader.fieldnames or []
            if "case_name" not in fieldnames:
                raise AnalysisError(f"{path.name}: missing required case_name column")
            rows = [dict(row) for row in reader]
    except OSError as exc:
        raise AnalysisError(f"cannot read {path.name}: {exc}") from exc
    except csv.Error as exc:
        raise AnalysisError(f"invalid CSV in {path.name}: {exc}") from exc
    if not rows:
        raise AnalysisError(f"{path.name}: contains no run rows")
    return _validate_rows(rows, path.name)


def _load_metadata(session_dir: Path) -> tuple[dict[str, Any], str | None]:
    path = session_dir / "metadata.json"
    if not path.is_file():
        return {}, None
    try:
        data = json.loads(
            _read_text(path), parse_constant=_reject_json_constant
        )
    except (OSError, json.JSONDecodeError, ValueError) as exc:
        return {}, f"metadata.json ignored ({exc})"
    if not isinstance(data, dict):
        return {}, "metadata.json ignored (root is not a JSON object)"
    return data, None


def load_session_rows(session_dir: Path) -> tuple[list[dict[str, Any]], str]:
    """Load run rows from runs.json, runs.jsonl, or runs.csv (first found)."""
    if not session_dir.exists():
        raise AnalysisError(f"session directory not found: {session_dir}")
    if not session_dir.is_dir():
        raise AnalysisError(f"session path is not a directory: {session_dir}")
    for name, loader in (
        ("runs.json", _load_json_rows),
        ("runs.jsonl", _load_jsonl_rows),
        ("runs.csv", _load_csv_rows),
    ):
        candidate = session_dir / name
        if candidate.is_file():
            return loader(candidate), name
    raise AnalysisError(
        f"no runs.json, runs.jsonl, or runs.csv found in session directory: {session_dir}"
    )


# ---------------------------------------------------------------------------
# Row field helpers
# ---------------------------------------------------------------------------


def _row_is_warmup(row: dict[str, Any]) -> bool:
    value = row.get("warmup", False)
    if isinstance(value, bool):
        return value
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        return bool(value)
    if isinstance(value, str):
        return value.strip().lower() in ("true", "1", "yes")
    return False


def _row_status(row: dict[str, Any]) -> str:
    value = row.get("status")
    if isinstance(value, str) and value.strip():
        return value.strip()
    return "unknown"


def _metric_value(row: dict[str, Any], metric: str) -> float | None:
    value = row.get(metric)
    if isinstance(value, bool) or value is None:
        return None
    if isinstance(value, (int, float)):
        number = float(value)
    elif isinstance(value, str):
        text = value.strip()
        if not text:
            return None
        try:
            number = float(text)
        except ValueError:
            return None
    else:
        return None
    return number if math.isfinite(number) else None


def _text_value(value: Any) -> str:
    if value is None:
        return ""
    return str(value)


# ---------------------------------------------------------------------------
# Statistics
# ---------------------------------------------------------------------------


def percentile(values: Sequence[float], p: float) -> float | None:
    """Linear-interpolation percentile (R type 7 / numpy default).

    Position is ``p * (n - 1)`` over the sorted values; empty -> None.
    """
    if not values:
        return None
    if not 0.0 <= p <= 1.0:
        raise ValueError(f"percentile p must be in [0, 1]; got {p!r}")
    ordered = sorted(float(value) for value in values)
    n = len(ordered)
    if n == 1:
        return ordered[0]
    position = (n - 1) * p
    lower = math.floor(position)
    upper = math.ceil(position)
    if lower == upper:
        return ordered[lower]
    fraction = position - lower
    return ordered[lower] + (ordered[upper] - ordered[lower]) * fraction


def derive_seed(base_seed: int, case_name: str, metric: str) -> int:
    """Derive a deterministic per-(case, metric) bootstrap seed."""
    payload = f"{base_seed}\x00{case_name}\x00{metric}".encode("utf-8")
    return int.from_bytes(hashlib.sha256(payload).digest()[:8], "big")


def summarize_values(
    values: Sequence[float],
    *,
    bootstrap_resamples: int,
    rng_seed: int,
) -> dict[str, Any]:
    """Compute descriptive statistics and percentile bootstrap CIs."""
    if bootstrap_resamples < 1:
        raise ValueError("bootstrap_resamples must be >= 1")
    numbers = [float(value) for value in values]
    result: dict[str, Any] = {"n": len(numbers)}
    for key in STAT_KEYS:
        result[key] = None
    if not numbers:
        return result

    n = len(numbers)
    ordered = sorted(numbers)
    median = percentile(ordered, 0.5)
    q1 = percentile(ordered, 0.25)
    q3 = percentile(ordered, 0.75)
    mean = statistics.fmean(numbers)
    result.update(
        {
            "median": median,
            "q1": q1,
            "q3": q3,
            "iqr": q3 - q1 if q1 is not None and q3 is not None else None,
            "mean": mean,
            "min": ordered[0],
            "max": ordered[-1],
        }
    )
    if n >= 2:
        variance = sum((value - mean) ** 2 for value in numbers) / (n - 1)
        result["sd"] = math.sqrt(variance)

        rng = random.Random(rng_seed)
        medians: list[float] = []
        means: list[float] = []
        for _ in range(bootstrap_resamples):
            sample = [numbers[rng.randrange(n)] for _ in range(n)]
            medians.append(statistics.median(sample))
            means.append(sum(sample) / n)
        result["ci95_median_low"] = percentile(medians, 0.025)
        result["ci95_median_high"] = percentile(medians, 0.975)
        result["ci95_mean_low"] = percentile(means, 0.025)
        result["ci95_mean_high"] = percentile(means, 0.975)
    return result


def _rank_samples(
    sample_a: Sequence[float], sample_b: Sequence[float]
) -> tuple[float, list[int]]:
    labeled = sorted(
        [(float(value), 0) for value in sample_a]
        + [(float(value), 1) for value in sample_b]
    )
    n_a = len(sample_a)
    rank_sum_a = 0.0
    tie_sizes: list[int] = []
    index = 0
    total = len(labeled)
    while index < total:
        end = index
        while end + 1 < total and labeled[end + 1][0] == labeled[index][0]:
            end += 1
        group_size = end - index + 1
        average_rank = (index + 1 + end + 1) / 2.0
        for position in range(index, end + 1):
            if labeled[position][1] == 0:
                rank_sum_a += average_rank
        if group_size > 1:
            tie_sizes.append(group_size)
        index = end + 1
    return rank_sum_a, tie_sizes


def mann_whitney_u(
    sample_a: Sequence[float], sample_b: Sequence[float]
) -> dict[str, float]:
    """Two-sided Mann-Whitney U test using normal approximation.

    Uses average ranks for ties, a tie-corrected variance, and a continuity
    correction of 0.5. No exact small-sample table is used.
    """
    if not sample_a or not sample_b:
        raise ValueError("Mann-Whitney U requires non-empty samples")
    n_a = len(sample_a)
    n_b = len(sample_b)
    rank_sum_a, tie_sizes = _rank_samples(sample_a, sample_b)
    u_a = rank_sum_a - n_a * (n_a + 1) / 2.0
    u_b = n_a * n_b - u_a
    mean_u = n_a * n_b / 2.0
    total = n_a + n_b
    tie_term = sum(size**3 - size for size in tie_sizes)
    variance = 0.0
    if total > 1:
        variance = (n_a * n_b / 12.0) * (
            (total + 1) - tie_term / (total * (total - 1))
        )
    sigma = math.sqrt(max(variance, 0.0))
    if sigma == 0.0:
        z = 0.0
        p_value = 1.0
    else:
        z = max(abs(u_a - mean_u) - 0.5, 0.0) / sigma
        p_value = min(1.0, math.erfc(z / math.sqrt(2.0)))
    return {
        "n_a": float(n_a),
        "n_b": float(n_b),
        "u_a": u_a,
        "u_b": u_b,
        "z": z,
        "p_value": p_value,
    }


def cliffs_delta(sample_a: Sequence[float], sample_b: Sequence[float]) -> float:
    """Cliff's delta for A vs B: P(A > B) - P(A < B), ties contribute 0."""
    if not sample_a or not sample_b:
        raise ValueError("Cliff's delta requires non-empty samples")
    greater = 0
    less = 0
    for value_a in sample_a:
        for value_b in sample_b:
            if value_a > value_b:
                greater += 1
            elif value_a < value_b:
                less += 1
    return (greater - less) / (len(sample_a) * len(sample_b))


def holm_bonferroni(p_values: Sequence[float]) -> list[float]:
    """Holm-Bonferroni adjusted p-values (step-down, monotone, capped at 1)."""
    count = len(p_values)
    if count == 0:
        return []
    for value in p_values:
        if not isinstance(value, (int, float)) or isinstance(value, bool):
            raise ValueError("p-values must be numbers")
        if not math.isfinite(float(value)) or not 0.0 <= float(value) <= 1.0:
            raise ValueError("p-values must be finite and within [0, 1]")
    # Deterministic tie-break by original position.
    order = sorted(range(count), key=lambda index: (float(p_values[index]), index))
    adjusted = [0.0] * count
    running = 0.0
    for rank, index in enumerate(order):
        candidate = (count - rank) * float(p_values[index])
        candidate = min(1.0, candidate)
        running = max(running, candidate)
        adjusted[index] = running
    return adjusted


# ---------------------------------------------------------------------------
# Per-case analysis and comparisons
# ---------------------------------------------------------------------------


def _row_list_to_summary(
    case_name: str,
    metric: str,
    values: Sequence[float],
    n_missing: int,
    *,
    bootstrap_resamples: int,
    seed: int,
) -> MetricSummary:
    stats = summarize_values(
        values,
        bootstrap_resamples=bootstrap_resamples,
        rng_seed=derive_seed(seed, case_name, metric),
    )
    return MetricSummary(
        case_name=case_name,
        metric=metric,
        n=stats["n"],
        n_missing=n_missing,
        median=stats["median"],
        q1=stats["q1"],
        q3=stats["q3"],
        iqr=stats["iqr"],
        mean=stats["mean"],
        sd=stats["sd"],
        minimum=stats["min"],
        maximum=stats["max"],
        ci95_median_low=stats["ci95_median_low"],
        ci95_median_high=stats["ci95_median_high"],
        ci95_mean_low=stats["ci95_mean_low"],
        ci95_mean_high=stats["ci95_mean_high"],
    )


def _values_for_metric_rows(
    rows: Sequence[dict[str, Any]], metric: str
) -> tuple[list[float], int]:
    values: list[float] = []
    missing = 0
    for row in rows:
        value = _metric_value(row, metric)
        if value is None:
            missing += 1
        else:
            values.append(value)
    return values, missing


def _metric_values_for_case(
    case_rows: Sequence[dict[str, Any]], metric: str, include_failed: bool
) -> list[float]:
    rows = [
        row
        for row in case_rows
        if include_failed or _row_status(row) == "ok"
    ]
    values, _missing = _values_for_metric_rows(rows, metric)
    return values


def pairwise_comparisons(
    selected_rows: Sequence[dict[str, Any]],
    cases: Sequence[str],
    all_case_names: Sequence[str],
    metric: str,
    *,
    include_failed: bool,
    explicit_pair: tuple[str, str] | None = None,
) -> ComparisonReport:
    known = set(all_case_names)
    if explicit_pair is not None:
        if len(explicit_pair) != 2:
            raise AnalysisError("--compare requires exactly two case names")
        case_a, case_b = explicit_pair
        if case_a == case_b:
            raise AnalysisError("--compare requires two distinct case names")
        unknown = [name for name in (case_a, case_b) if name not in known]
        if unknown:
            available = ", ".join(sorted(known)) or "none"
            raise AnalysisError(
                f"--compare: unknown case(s): {', '.join(unknown)}; available: {available}"
            )
        pairs = [(case_a, case_b)]
        scope = f"explicit pair: {case_a} vs {case_b}"
        considered = [case_a, case_b]
    else:
        pairs = [
            (cases[i], cases[j])
            for i in range(len(cases))
            for j in range(i + 1, len(cases))
        ]
        scope = f"all case pairs among {len(cases)} case(s)"
        considered = list(cases)

    values_by_case: dict[str, list[float]] = {}
    for name in considered:
        case_rows = [row for row in selected_rows if row.get("case_name") == name]
        values_by_case[name] = _metric_values_for_case(case_rows, metric, include_failed)

    provisional: list[ComparisonResult] = []
    skipped: list[SkippedPair] = []
    for case_a, case_b in pairs:
        values_a = values_by_case.get(case_a, [])
        values_b = values_by_case.get(case_b, [])
        n_a = len(values_a)
        n_b = len(values_b)
        if n_a < MIN_COMPARE_N or n_b < MIN_COMPARE_N:
            skipped.append(
                SkippedPair(
                    case_a=case_a,
                    case_b=case_b,
                    n_a=n_a,
                    n_b=n_b,
                    reason=(
                        f"requires n >= {MIN_COMPARE_N} per case after filtering "
                        f"(n_A={n_a}, n_B={n_b})"
                    ),
                )
            )
            continue
        test = mann_whitney_u(values_a, values_b)
        delta = cliffs_delta(values_a, values_b)
        provisional.append(
            ComparisonResult(
                case_a=case_a,
                case_b=case_b,
                n_a=n_a,
                n_b=n_b,
                median_a=statistics.median(values_a),
                median_b=statistics.median(values_b),
                u_a=test["u_a"],
                cliff_delta=delta,
                p_raw=test["p_value"],
            )
        )

    adjusted = holm_bonferroni([item.p_raw for item in provisional])
    tested = [
        replace(item, p_holm=adj, significant=adj <= ALPHA)
        for item, adj in zip(provisional, adjusted)
    ]
    return ComparisonReport(
        metric=metric,
        scope=scope,
        tested=tuple(tested),
        skipped=tuple(skipped),
        alpha=ALPHA,
        min_n=MIN_COMPARE_N,
    )


def _build_case_summaries(
    rows: Sequence[dict[str, Any]],
    selected_rows: Sequence[dict[str, Any]],
    metrics: Sequence[str],
    *,
    include_failed: bool,
    bootstrap_resamples: int,
    seed: int,
) -> tuple[list[CaseSummary], dict[str, int], list[FailureRecord]]:
    case_names: list[str] = []
    for row in selected_rows:
        name = str(row["case_name"])
        if name not in case_names:
            case_names.append(name)

    failures: list[FailureRecord] = []
    status_totals: dict[str, int] = {}
    for row in selected_rows:
        status = _row_status(row)
        status_totals[status] = status_totals.get(status, 0) + 1
        if status != "ok":
            failures.append(
                FailureRecord(
                    case_name=str(row["case_name"]),
                    run_label=_text_value(row.get("run_label")),
                    run_order=_text_value(row.get("run_order")),
                    status=status,
                    error=_text_value(row.get("error")),
                )
            )

    cases: list[CaseSummary] = []
    for name in case_names:
        case_selected = [
            row for row in selected_rows if row.get("case_name") == name
        ]
        warmup_present = sum(
            1
            for row in rows
            if row.get("case_name") == name and _row_is_warmup(row)
        )
        status_counts: dict[str, int] = {}
        for row in case_selected:
            status = _row_status(row)
            status_counts[status] = status_counts.get(status, 0) + 1
        n_ok = status_counts.get("ok", 0)
        n_total = len(case_selected)
        metric_rows = (
            case_selected
            if include_failed
            else [row for row in case_selected if _row_status(row) == "ok"]
        )
        metric_summaries: list[MetricSummary] = []
        for metric in metrics:
            values, missing = _values_for_metric_rows(metric_rows, metric)
            metric_summaries.append(
                _row_list_to_summary(
                    name,
                    metric,
                    values,
                    missing,
                    bootstrap_resamples=bootstrap_resamples,
                    seed=seed,
                )
            )
        cases.append(
            CaseSummary(
                case_name=name,
                n_total=n_total,
                n_ok=n_ok,
                n_failed_other=n_total - n_ok,
                status_counts=dict(sorted(status_counts.items())),
                warmup_rows_present=warmup_present,
                metrics=tuple(metric_summaries),
            )
        )
    return cases, dict(sorted(status_totals.items())), failures


# ---------------------------------------------------------------------------
# Formatting and output writers
# ---------------------------------------------------------------------------


def _md_cell(value: Any) -> str:
    return str(value).replace("|", "\\|").replace("\n", " ").replace("\r", " ")


def _fmt_num(value: float | None, digits: int = 3) -> str:
    if value is None:
        return "n/a"
    return f"{value:.{digits}f}"


def _fmt_ci(low: float | None, high: float | None, digits: int = 3) -> str:
    if low is None or high is None:
        return "n/a"
    return f"{low:.{digits}f} to {high:.{digits}f}"


def _fmt_p(value: float) -> str:
    if value == 0.0:
        return "0"
    if value < 0.0001:
        return f"{value:.2e}"
    return f"{value:.6g}"


def _csv_float(value: float | None) -> str:
    return "" if value is None else f"{value:.6f}"


def _summary_csv_row(summary: MetricSummary) -> list[str]:
    return [
        summary.case_name,
        summary.metric,
        str(summary.n),
        _csv_float(summary.median),
        _csv_float(summary.q1),
        _csv_float(summary.q3),
        _csv_float(summary.iqr),
        _csv_float(summary.mean),
        _csv_float(summary.sd),
        _csv_float(summary.minimum),
        _csv_float(summary.maximum),
        _csv_float(summary.ci95_median_low),
        _csv_float(summary.ci95_median_high),
        _csv_float(summary.ci95_mean_low),
        _csv_float(summary.ci95_mean_high),
    ]


def write_analysis_csv(path: Path, cases: Sequence[CaseSummary]) -> None:
    with open(path, "w", encoding="utf-8", newline="") as handle:
        writer = csv.writer(handle, lineterminator="\n")
        writer.writerow(ANALYSIS_CSV_COLUMNS)
        for case in cases:
            for summary in case.metrics:
                writer.writerow(_summary_csv_row(summary))


def _metadata_lines(
    session_dir: Path, metadata: dict[str, Any], metadata_note: str | None
) -> list[str]:
    session_id = metadata.get("session_id") or session_dir.name
    lines = [f"- Session: {_md_cell(session_id)}"]
    if metadata:
        for key in (
            "started_utc",
            "finished_utc",
            "harness_version",
            "git_commit",
            "git_dirty",
            "config_file_name",
        ):
            if key in metadata:
                lines.append(f"- Metadata `{key}`: {_md_cell(metadata[key])}")
    else:
        lines.append("- Session metadata: metadata.json not present")
    if metadata_note:
        lines.append(f"- Metadata note: {_md_cell(metadata_note)}")
    return lines


def build_summary_md(result: AnalysisResult) -> str:
    lines: list[str] = ["# phone-as-webcam benchmark analysis", ""]
    lines.extend(_metadata_lines(result.session_dir, result.metadata, result.metadata_note))
    lines.extend(
        [
            f"- Source rows: `{result.source}` ({result.total_rows} rows loaded)",
            f"- Filters: warm-up rows {'included' if result.include_warmup else 'excluded'}"
            f" ({result.excluded_warmup_rows} excluded); metric rows "
            + ("all statuses included" if result.include_failed else "status == `ok` only"),
            f"- Metrics: {', '.join(f'`{m}`' for m in result.metrics)}",
            f"- Bootstrap: {result.bootstrap_resamples} resamples; seed {result.seed}; "
            "per-(case, metric) SHA-256 derived RNG; 2.5/97.5 percentile CI",
            "- Unit of analysis: run (warm-up and measured rows are per-run records; "
            "frames inside a run are not independent observations)",
            "",
            "## Status summary",
            "",
            f"Selected rows: {result.selected_rows} of {result.total_rows} loaded rows; "
            f"warm-up rows excluded: {result.excluded_warmup_rows}; non-ok rows excluded "
            f"from metric summaries: "
            f"{len(result.failures) if not result.include_failed else 0}.",
            "",
            "| Case | n_total | n_ok | n_failed_other | Warm-up rows present | Status counts |",
            "|---|---|---|---|---|---|",
        ]
    )
    for case in result.cases:
        statuses = ", ".join(
            f"{key}={value}" for key, value in sorted(case.status_counts.items())
        )
        lines.append(
            "| "
            + " | ".join(
                _md_cell(cell)
                for cell in (
                    case.case_name,
                    case.n_total,
                    case.n_ok,
                    case.n_failed_other,
                    case.warmup_rows_present,
                    statuses or "none",
                )
            )
            + " |"
        )
    lines.extend(
        [
            "",
            "### Failures (non-ok rows among selected rows)",
            "",
        ]
    )
    if result.failures:
        lines.extend(
            [
                "| Case | Run | run_order | Status | Error |",
                "|---|---|---|---|---|",
            ]
        )
        for failure in result.failures:
            lines.append(
                "| "
                + " | ".join(
                    _md_cell(cell)
                    for cell in (
                        failure.case_name,
                        failure.run_label or "n/a",
                        failure.run_order or "n/a",
                        failure.status,
                        failure.error or "n/a",
                    )
                )
                + " |"
            )
    else:
        lines.append("No non-ok rows among the selected rows.")

    lines.extend(
        [
            "",
            "## Metric summaries",
            "",
            "Values use the selected rows, scoped by the flags above. `n` counts finite "
            "numeric values; `missing` counts included rows with null/missing values "
            "that were skipped. SD is the sample standard deviation (n-1). Bootstrap CIs "
            "and SD are reported as `n/a` when n < 2.",
        ]
    )
    for metric in result.metrics:
        lines.extend(
            [
                "",
                f"### `{metric}`",
                "",
                "| Case | n | missing | median | Q1 | Q3 | IQR | mean | SD | min | max | "
                "95% CI median | 95% CI mean |",
                "|---|---|---|---|---|---|---|---|---|---|---|---|---|",
            ]
        )
        for case in result.cases:
            summary = next(item for item in case.metrics if item.metric == metric)
            cells = [
                summary.case_name,
                summary.n,
                summary.n_missing,
                _fmt_num(summary.median),
                _fmt_num(summary.q1),
                _fmt_num(summary.q3),
                _fmt_num(summary.iqr),
                _fmt_num(summary.mean),
                _fmt_num(summary.sd),
                _fmt_num(summary.minimum),
                _fmt_num(summary.maximum),
                _fmt_ci(summary.ci95_median_low, summary.ci95_median_high),
                _fmt_ci(summary.ci95_mean_low, summary.ci95_mean_high),
            ]
            lines.append(
                "| " + " | ".join(_md_cell(cell) for cell in cells) + " |"
            )

    lines.extend(
        [
            "",
            "## Method notes",
            "",
            "- Quantiles (median, Q1, Q3) use linear interpolation at position "
            "`p * (n - 1)` over sorted values; `IQR = Q3 - Q1`.",
            "- Mean is the arithmetic mean. SD is the sample standard deviation "
            "`sqrt(sum((x - mean)^2) / (n - 1))`, undefined for n < 2.",
            "- Bootstrap CIs are percentile bootstrap intervals over runs: resample n "
            "values with replacement `B` times, recompute median/mean, and take the "
            "2.5th and 97.5th percentiles with the same linear-interpolation rule. "
            "CIs and SD are n/a for n < 2.",
            "- Randomness is deterministic: each (case, metric) uses the first 64 bits "
            "of SHA-256 of `<seed>\\0<case_name>\\0<metric>` as the `random.Random` seed, "
            "so output does not depend on case/metric iteration order.",
            "- Default metric rows are measured runs with status `ok`; warm-up rows are "
            "excluded unless `--include-warmup`; non-ok rows are excluded from metric "
            "summaries unless `--include-failed`, and are always listed in the status "
            "summary. Missing or non-finite metric values are skipped and counted per "
            "case/metric.",
            "- `analysis.csv` contains the tidy per-case/metric table without the "
            "`missing` count column (that count is in this Markdown report).",
        ]
    )

    lines.extend(["", "## Warnings and interpretation", ""])
    warnings: list[str] = []
    warnings.append(
        "Pseudo-replication: the run is the unit of analysis. Frames, packets, or "
        "samples inside one run are not independent observations and must not be "
        "treated as n for these summaries; only run rows are aggregated here."
    )
    small_n: list[str] = []
    zero_n: list[str] = []
    missing_notes: list[str] = []
    for case in result.cases:
        for summary in case.metrics:
            key = f"{summary.case_name}/{summary.metric}"
            if summary.n == 0:
                zero_n.append(key)
            elif summary.n < 5:
                small_n.append(f"{key} (n={summary.n})")
            if summary.n_missing > 0:
                included_rows = summary.n + summary.n_missing
                missing_notes.append(
                    f"{key} (missing={summary.n_missing}/{included_rows})"
                )
    if small_n:
        warnings.append(
            "Small n (n < 5) makes medians, SD, and bootstrap CIs unstable and "
            "sensitive to single runs: " + "; ".join(small_n) + ". Prefer descriptive "
            "reporting, show raw run values/distributions, and do not over-interpret."
        )
    else:
        warnings.append("No case/metric summary has 0 < n < 5.")
    if zero_n:
        warnings.append(
            "No finite values were available for: " + "; ".join(zero_n)
            + " (shown as n/a)."
        )
    if missing_notes:
        warnings.append(
            "Missing/null values were skipped per metric (not imputed): "
            + "; ".join(missing_notes)
            + "."
        )
    warnings.append(
        "Non-normal distributions: percentile bootstrap CIs do not assume normality, "
        "but with few runs they are wide/discrete and coverage can be poor; they are "
        "not a substitute for inspecting run-level distributions and are not BCa or "
        "bias-corrected intervals."
    )
    if result.failures:
        if result.include_failed:
            warnings.append(
                f"{len(result.failures)} non-ok row(s) are included in metric summaries "
                "by request; failed/timeout/missing-summary counters may be partial or "
                "biased."
            )
        else:
            warnings.append(
                f"{len(result.failures)} non-ok row(s) are excluded from metric "
                "summaries; failures are reported in the status summary, and excluding "
                "them can bias summaries if failures are not missing at random."
            )
    else:
        warnings.append("No non-ok rows among selected rows.")
    warnings.append(
        "Run order and pairing: cases run sequentially in config order unless the "
        "operator randomized them; runs may be confounded by thermal drift or order "
        "effects. Summaries here are unpaired, and any pairwise comparisons are "
        "exploratory (see comparisons.md when requested)."
    )
    if result.include_warmup:
        warnings.append(
            "Warm-up rows are included by request; warm-up behavior is typically "
            "non-stationary and should not be pooled with steady-state runs for final "
            "claims."
        )
    if result.comparisons is not None:
        warnings.append(
            "Exploratory pairwise comparisons are in comparisons.md: Mann-Whitney U "
            "(normal approximation), Cliff's delta, and Holm-Bonferroni across tested "
            "pairs. They assume independent samples from fixed, possibly ordered "
            "conditions and are not causal evidence (plan section 7; D10-D12 caution)."
        )
    warnings.append(
        "No p-values, equivalence claims, or causal conclusions are made from these "
        "per-case summaries."
    )
    lines.extend(f"- {item}" for item in warnings)
    lines.append("")
    return "\n".join(lines)


def _comparison_table_header() -> list[str]:
    return [
        "| Case A | Case B | n_A | n_B | median_A | median_B | U_A | Cliff's delta | "
        "p (raw) | p (Holm) | significant (alpha=0.05) |",
        "|---|---|---|---|---|---|---|---|---|---|---|",
    ]


def build_comparisons_md(result: AnalysisResult) -> str:
    report = result.comparisons
    if report is None:
        return ""
    lines = [
        "# phone-as-webcam exploratory pairwise comparisons",
        "",
        f"- Metric: `{report.metric}`",
        f"- Scope: {report.scope}",
        f"- Rows: warm-up rows {'included' if result.include_warmup else 'excluded'}; "
        "values from "
        + ("all selected statuses" if result.include_failed else "status == `ok` rows only")
        + "; per-run metric values are used directly (run = unit of analysis).",
        f"- Eligibility: both cases need n >= {report.min_n} finite values after "
        "filtering; skipped pairs are listed below and are not part of the "
        "Holm-Bonferroni family.",
        "- Test: two-sided Mann-Whitney U for independent samples, normal "
        "approximation with continuity correction (0.5) and tie correction; "
        "p-values are approximate.",
        "- U_A is the Mann-Whitney U statistic for case A: number of (A > B) pairs "
        "plus half of tied pairs; smaller U_A means A tends to be lower than B.",
        "- Effect size: Cliff's delta for A vs B, `(A > B count - A < B count) / "
        "(n_A * n_B)` with ties contributing 0; positive means A tends to be larger; "
        "range [-1, 1].",
        "- Multiple comparisons: Holm-Bonferroni step-down adjusted p-values across "
        f"tested pairs only; alpha = {report.alpha} (significant when p_Holm <= alpha).",
        "- Caveat: exploratory comparisons only. Cases may have been run in fixed "
        "order, may not be randomized, and are treated as independent unpaired "
        "samples. Small n makes p-values and effect sizes unstable; report effect "
        "sizes and raw run distributions, not p-values alone (plan section 7; "
        "D10-D12 caution about rigorous repetitions, statistical tests, and effect "
        "sizes).",
        "",
        "## Tested pairs",
        "",
    ]
    if report.tested:
        lines.extend(_comparison_table_header())
        for item in report.tested:
            cells = [
                item.case_a,
                item.case_b,
                item.n_a,
                item.n_b,
                _fmt_num(item.median_a),
                _fmt_num(item.median_b),
                _fmt_num(item.u_a, 2),
                _fmt_num(item.cliff_delta, 4),
                _fmt_p(item.p_raw),
                _fmt_p(item.p_holm if item.p_holm is not None else item.p_raw),
                "yes" if item.significant else "no",
            ]
            lines.append(
                "| " + " | ".join(_md_cell(cell) for cell in cells) + " |"
            )
    else:
        lines.append("No pairs met the eligibility threshold.")

    lines.extend(["", "## Skipped pairs", ""])
    if report.skipped:
        lines.extend(
            [
                "| Case A | Case B | n_A | n_B | Reason |",
                "|---|---|---|---|---|",
            ]
        )
        for pair in report.skipped:
            lines.append(
                "| "
                + " | ".join(
                    _md_cell(cell)
                    for cell in (pair.case_a, pair.case_b, pair.n_a, pair.n_b, pair.reason)
                )
                + " |"
            )
    else:
        lines.append("None.")
    lines.append("")
    return "\n".join(lines)


# ---------------------------------------------------------------------------
# Session analysis entry point
# ---------------------------------------------------------------------------


def _normalize_metrics(metrics: Sequence[str]) -> tuple[str, ...]:
    result: list[str] = []
    seen: set[str] = set()
    for raw in metrics:
        name = raw.strip()
        if not name:
            raise AnalysisError("metric names must be non-empty")
        if name not in seen:
            result.append(name)
            seen.add(name)
    if not result:
        raise AnalysisError("at least one metric is required")
    return tuple(result)


def analyze_session(
    session_dir: Path | str,
    *,
    out_dir: Path | str | None = None,
    metrics: Sequence[str] = DEFAULT_METRICS,
    include_warmup: bool = False,
    include_failed: bool = False,
    bootstrap_resamples: int = DEFAULT_BOOTSTRAP_RESAMPLES,
    seed: int = DEFAULT_SEED,
    compare_metric: str | None = None,
    compare_pair: Sequence[str] | None = None,
    output_format: str = "both",
) -> AnalysisResult:
    """Analyze one session directory and write analysis outputs."""
    session_path = Path(session_dir).resolve()
    if bootstrap_resamples < 1:
        raise AnalysisError("--bootstrap must be an integer >= 1")
    if output_format not in ("md", "csv", "both"):
        raise AnalysisError("format must be one of: md, csv, both")
    metric_names = _normalize_metrics(metrics)
    if compare_pair is not None:
        if compare_metric is None or not compare_metric.strip():
            raise AnalysisError("--compare requires --compare-metric METRIC")
        if len(compare_pair) != 2:
            raise AnalysisError("--compare requires exactly two case names")
        if compare_pair[0] == compare_pair[1]:
            raise AnalysisError("--compare requires two distinct case names")
    if compare_metric is not None and not compare_metric.strip():
        raise AnalysisError("--compare-metric must be a non-empty metric name")

    rows, source = load_session_rows(session_path)
    metadata, metadata_note = _load_metadata(session_path)
    all_case_names: list[str] = []
    for row in rows:
        name = str(row["case_name"])
        if name not in all_case_names:
            all_case_names.append(name)

    selected_rows = [
        row for row in rows if include_warmup or not _row_is_warmup(row)
    ]
    if not selected_rows:
        raise AnalysisError(
            "no measured rows remain after excluding warm-up rows "
            "(use --include-warmup to include them)"
        )

    cases, status_totals, failures = _build_case_summaries(
        rows,
        selected_rows,
        metric_names,
        include_failed=include_failed,
        bootstrap_resamples=bootstrap_resamples,
        seed=seed,
    )
    selected_case_names = [case.case_name for case in cases]
    comparisons: ComparisonReport | None = None
    if compare_metric is not None:
        explicit = (
            (compare_pair[0], compare_pair[1]) if compare_pair is not None else None
        )
        comparisons = pairwise_comparisons(
            selected_rows,
            selected_case_names,
            all_case_names,
            compare_metric.strip(),
            include_failed=include_failed,
            explicit_pair=explicit,
        )

    if out_dir is None:
        out_path = session_path / "analysis"
    else:
        out_path = Path(out_dir).resolve()
    if out_path.exists() and not out_path.is_dir():
        raise AnalysisError(f"output path exists and is not a directory: {out_path}")
    try:
        out_path.mkdir(parents=True, exist_ok=True)
    except OSError as exc:
        raise AnalysisError(f"cannot create output directory {out_path}: {exc}") from exc

    written: list[Path] = []
    total_rows = len(rows)
    excluded_warmup = 0 if include_warmup else total_rows - len(selected_rows)
    result = AnalysisResult(
        session_dir=session_path,
        out_dir=out_path,
        source=source,
        metrics=metric_names,
        include_warmup=include_warmup,
        include_failed=include_failed,
        bootstrap_resamples=bootstrap_resamples,
        seed=seed,
        total_rows=total_rows,
        selected_rows=len(selected_rows),
        excluded_warmup_rows=excluded_warmup,
        status_totals=status_totals,
        failures=tuple(failures),
        cases=tuple(cases),
        metadata=metadata,
        metadata_note=metadata_note,
        comparisons=comparisons,
        written_files=(),
    )

    try:
        if output_format in ("md", "both"):
            path = out_path / "analysis-summary.md"
            path.write_text(build_summary_md(result), encoding="utf-8", newline="\n")
            written.append(path)
        if output_format in ("csv", "both"):
            path = out_path / "analysis.csv"
            write_analysis_csv(path, cases)
            written.append(path)
        if comparisons is not None:
            path = out_path / "comparisons.md"
            path.write_text(
                build_comparisons_md(result), encoding="utf-8", newline="\n"
            )
            written.append(path)
    except OSError as exc:
        raise AnalysisError(f"cannot write analysis outputs to {out_path}: {exc}") from exc
    return replace(result, written_files=tuple(written))


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def _positive_int(raw: str) -> int:
    try:
        value = int(raw)
    except ValueError as exc:
        raise argparse.ArgumentTypeError(f"expected an integer, got {raw!r}") from exc
    if value < 1:
        raise argparse.ArgumentTypeError(f"expected an integer >= 1, got {value}")
    return value


def parse_args(argv: Sequence[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="analyze.py",
        description=(
            "Analyze a phone-as-webcam benchmark session directory and write "
            "reproducible summary tables and optional pairwise comparisons."
        ),
    )
    parser.add_argument(
        "session_dir",
        metavar="SESSION_DIR",
        help="Benchmark session directory containing runs.json/jsonl/csv",
    )
    parser.add_argument(
        "--out-dir",
        metavar="DIR",
        default=None,
        help="Output directory (default: <session_dir>/analysis/)",
    )
    parser.add_argument(
        "--metrics",
        metavar="M1,M2,...",
        default=",".join(DEFAULT_METRICS),
        help="Comma-separated metric columns (default: %(default)s)",
    )
    parser.add_argument(
        "--include-warmup",
        action="store_true",
        help="Include warm-up rows in summaries (default: exclude)",
    )
    parser.add_argument(
        "--include-failed",
        action="store_true",
        help=(
            "Include non-ok rows in metric summaries (default: status == ok only; "
            "failures are always listed in the status summary)"
        ),
    )
    parser.add_argument(
        "--bootstrap",
        metavar="N",
        type=_positive_int,
        default=DEFAULT_BOOTSTRAP_RESAMPLES,
        help="Bootstrap resamples for 95%% CIs (default: %(default)s)",
    )
    parser.add_argument(
        "--seed",
        metavar="SEED",
        type=int,
        default=DEFAULT_SEED,
        help="Base bootstrap seed (default: %(default)s)",
    )
    parser.add_argument(
        "--compare-metric",
        metavar="METRIC",
        default=None,
        help=(
            "Run exploratory pairwise Mann-Whitney U/Cliff's delta/Holm comparisons "
            "for this metric (all case pairs with n >= 3) and write comparisons.md"
        ),
    )
    parser.add_argument(
        "--compare",
        nargs=2,
        metavar=("CASE_A", "CASE_B"),
        default=None,
        help="Restrict --compare-metric comparisons to this explicit case pair",
    )
    parser.add_argument(
        "--format",
        choices=("md", "csv", "both"),
        default="both",
        help="Which analysis tables to write besides comparisons.md (default: both)",
    )
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        metrics = [part.strip() for part in args.metrics.split(",")]
        if not args.metrics.strip() or any(not part for part in metrics):
            raise AnalysisError(
                "--metrics must be a comma-separated list of non-empty metric names"
            )
        result = analyze_session(
            args.session_dir,
            out_dir=args.out_dir,
            metrics=metrics,
            include_warmup=args.include_warmup,
            include_failed=args.include_failed,
            bootstrap_resamples=args.bootstrap,
            seed=args.seed,
            compare_metric=args.compare_metric,
            compare_pair=args.compare,
            output_format=args.format,
        )
    except AnalysisError as exc:
        print(f"analyze.py: error: {exc}", file=sys.stderr)
        return 2
    files = ", ".join(path.name for path in result.written_files)
    print(
        f"Wrote {len(result.written_files)} file(s) ({files}) to {result.out_dir} "
        f"from {result.source} ({len(result.cases)} case(s), "
        f"{result.selected_rows} selected row(s))"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
