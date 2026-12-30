"""Unit and end-to-end tests for tools/bench/analyze.py."""

from __future__ import annotations

import contextlib
import csv
import io
import json
import math
import sys
import tempfile
import unittest
from pathlib import Path

BENCH_DIR = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCH_DIR))

import analyze  # noqa: E402
import bench  # noqa: E402


def make_row(
    case_name: str,
    run_index: int = 1,
    *,
    warmup: bool = False,
    status: str = "ok",
    **metrics,
):
    """Build a synthetic bench.py-like run row."""
    elapsed = metrics.pop("elapsed_seconds", 60.0)
    row = {
        "harness_version": "0.1.0",
        "case_name": case_name,
        "case_order": 1,
        "run_label": "warmup-01" if warmup else f"run-{run_index:02d}",
        "run_index": 0 if warmup else run_index,
        "run_order": 1 if warmup else run_index,
        "warmup": warmup,
        "started_utc": "2026-12-28T00:00:00.000Z",
        "finished_utc": "2026-12-28T00:00:01.000Z",
        "elapsed_seconds": elapsed,
        "requested_duration_seconds": 60,
        "exit_code": 0 if status == "ok" else 1,
        "status": status,
        "error": None if status == "ok" else f"simulated {status}",
        "summary_source": "summary.txt" if status == "ok" else None,
        "tags": [],
        "metadata": {},
        "case_metadata": {},
    }
    row.update(metrics)
    return row


def write_session(
    directory: Path,
    rows: list[dict],
    *,
    filename: str = "runs.json",
    metadata: dict | None = None,
) -> Path:
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / filename
    if filename.endswith(".jsonl"):
        text = "".join(json.dumps(row) + "\n" for row in rows)
    else:
        text = json.dumps(rows, indent=2) + "\n"
    path.write_text(text, encoding="utf-8", newline="\n")
    if metadata is not None:
        (directory / "metadata.json").write_text(
            json.dumps(metadata, indent=2) + "\n", encoding="utf-8", newline="\n"
        )
    return directory


def read_csv_rows(path: Path) -> tuple[list[dict[str, str]], list[str]]:
    with open(path, "r", encoding="utf-8", newline="") as handle:
        reader = csv.DictReader(handle)
        rows = list(reader)
        return rows, list(reader.fieldnames or [])


def sample_rows() -> list[dict]:
    case_a_warmup = make_row(
        "case_a", warmup=True, fps_decoded=999.0, frame_drop_pct=99.0
    )
    case_a_rows = [
        make_row("case_a", 1, fps_decoded=10.0, frame_drop_pct=0.1),
        make_row("case_a", 2, fps_decoded=20.0, frame_drop_pct=0.2),
        make_row("case_a", 3, fps_decoded=30.0, frame_drop_pct=0.3),
        make_row(
            "case_a", 4, status="failed", fps_decoded=1000.0, frame_drop_pct=50.0
        ),
        make_row(
            "case_a", 5, status="timeout", fps_decoded=None, frame_drop_pct=None
        ),
    ]
    case_b_rows = [
        make_row("case_b", 1, fps_decoded=40.0, frame_drop_pct=None),
        make_row("case_b", 2, fps_decoded=50.0, frame_drop_pct=5.0),
        make_row("case_b", 3),  # metrics missing entirely
    ]
    return [case_a_warmup, *case_a_rows, *case_b_rows]


def metric_from(result: analyze.AnalysisResult, case_name: str, metric: str):
    case = next(item for item in result.cases if item.case_name == case_name)
    return next(item for item in case.metrics if item.metric == metric)


class DescriptiveStatisticsTests(unittest.TestCase):
    def test_percentile_linear_interpolation(self):
        values = [1.0, 2.0, 3.0, 4.0]
        self.assertEqual(analyze.percentile(values, 0.0), 1.0)
        self.assertEqual(analyze.percentile(values, 0.25), 1.75)
        self.assertEqual(analyze.percentile(values, 0.5), 2.5)
        self.assertEqual(analyze.percentile(values, 0.75), 3.25)
        self.assertEqual(analyze.percentile(values, 1.0), 4.0)
        self.assertEqual(analyze.percentile([10.0, 20.0, 30.0], 0.5), 20.0)
        self.assertEqual(analyze.percentile([7.0], 0.25), 7.0)
        self.assertIsNone(analyze.percentile([], 0.5))
        with self.assertRaises(ValueError):
            analyze.percentile([1.0], 1.5)

    def test_summarize_known_values(self):
        stats = analyze.summarize_values(
            [10.0, 20.0, 30.0, 40.0, 50.0],
            bootstrap_resamples=200,
            rng_seed=7,
        )
        self.assertEqual(stats["n"], 5)
        self.assertEqual(stats["median"], 30.0)
        self.assertEqual(stats["q1"], 20.0)
        self.assertEqual(stats["q3"], 40.0)
        self.assertEqual(stats["iqr"], 20.0)
        self.assertEqual(stats["mean"], 30.0)
        self.assertAlmostEqual(stats["sd"], math.sqrt(250.0), places=12)
        self.assertEqual(stats["min"], 10.0)
        self.assertEqual(stats["max"], 50.0)
        self.assertLessEqual(stats["ci95_median_low"], stats["ci95_median_high"])
        self.assertLessEqual(stats["ci95_mean_low"], stats["ci95_mean_high"])

        even = analyze.summarize_values(
            [1.0, 2.0, 3.0, 4.0], bootstrap_resamples=50, rng_seed=3
        )
        self.assertEqual(even["median"], 2.5)
        self.assertEqual(even["q1"], 1.75)
        self.assertEqual(even["q3"], 3.25)
        self.assertEqual(even["iqr"], 1.5)
        self.assertEqual(even["mean"], 2.5)
        self.assertAlmostEqual(even["sd"], math.sqrt(5.0 / 3.0), places=12)

    def test_small_n_is_graceful(self):
        one = analyze.summarize_values(
            [5.0], bootstrap_resamples=50, rng_seed=1
        )
        self.assertEqual(one["n"], 1)
        self.assertEqual(one["median"], 5.0)
        self.assertEqual(one["q1"], 5.0)
        self.assertEqual(one["q3"], 5.0)
        self.assertEqual(one["iqr"], 0.0)
        self.assertEqual(one["mean"], 5.0)
        self.assertIsNone(one["sd"])
        self.assertIsNone(one["ci95_median_low"])
        self.assertIsNone(one["ci95_median_high"])
        self.assertIsNone(one["ci95_mean_low"])
        self.assertIsNone(one["ci95_mean_high"])

        two = analyze.summarize_values(
            [1.0, 3.0], bootstrap_resamples=200, rng_seed=1
        )
        self.assertEqual(two["median"], 2.0)
        self.assertAlmostEqual(two["sd"], math.sqrt(2.0), places=12)
        self.assertIsNotNone(two["ci95_median_low"])
        self.assertLessEqual(two["ci95_median_low"], two["ci95_median_high"])

        empty = analyze.summarize_values(
            [], bootstrap_resamples=50, rng_seed=1
        )
        self.assertEqual(empty["n"], 0)
        for key in analyze.STAT_KEYS:
            self.assertIsNone(empty[key], key)
        with self.assertRaises(ValueError):
            analyze.summarize_values([1.0, 2.0], bootstrap_resamples=0, rng_seed=1)

    def test_bootstrap_determinism_and_seed_derivation(self):
        values = [10.5, 11.25, 9.75, 13.5, 12.0, 8.5]
        first = analyze.summarize_values(
            values, bootstrap_resamples=500, rng_seed=20261228
        )
        second = analyze.summarize_values(
            values, bootstrap_resamples=500, rng_seed=20261228
        )
        self.assertEqual(first, second)

        seed_a = analyze.derive_seed(20261228, "case_a", "fps_decoded")
        seed_b = analyze.derive_seed(20261228, "case_a", "fps_decoded")
        seed_c = analyze.derive_seed(20261228, "case_b", "fps_decoded")
        seed_d = analyze.derive_seed(20261228, "case_a", "bitrate_kbps")
        self.assertEqual(seed_a, seed_b)
        self.assertNotEqual(seed_a, seed_c)
        self.assertNotEqual(seed_a, seed_d)

        other = analyze.summarize_values(
            values, bootstrap_resamples=500, rng_seed=20261229
        )
        self.assertNotEqual(first["ci95_mean_low"], other["ci95_mean_low"])


class MannWhitneyAndHolmTests(unittest.TestCase):
    def test_mann_whitney_separated_no_ties(self):
        result = analyze.mann_whitney_u(
            [1, 2, 3, 4, 5], [6, 7, 8, 9, 10]
        )
        self.assertEqual(result["u_a"], 0.0)
        self.assertEqual(result["u_b"], 25.0)
        self.assertAlmostEqual(result["p_value"], 0.01218578035534482, places=12)
        self.assertEqual(
            analyze.cliffs_delta([1, 2, 3, 4, 5], [6, 7, 8, 9, 10]), -1.0
        )

        swapped = analyze.mann_whitney_u(
            [6, 7, 8, 9, 10], [1, 2, 3, 4, 5]
        )
        self.assertEqual(swapped["u_a"], 25.0)
        self.assertEqual(swapped["u_b"], 0.0)
        self.assertAlmostEqual(swapped["p_value"], result["p_value"], places=12)
        self.assertEqual(
            analyze.cliffs_delta([6, 7, 8, 9, 10], [1, 2, 3, 4, 5]), 1.0
        )

    def test_mann_whitney_ties_and_continuity_correction(self):
        sample_a = [1, 2, 2, 3]
        sample_b = [2, 3, 4]
        result = analyze.mann_whitney_u(sample_a, sample_b)
        self.assertEqual(result["u_a"], 2.5)
        self.assertEqual(result["u_b"], 9.5)
        self.assertAlmostEqual(result["p_value"], 0.2663799233424826, places=12)
        delta = analyze.cliffs_delta(sample_a, sample_b)
        self.assertAlmostEqual(delta, -7.0 / 12.0, places=12)
        self.assertAlmostEqual(
            delta, 2.0 * result["u_a"] / (len(sample_a) * len(sample_b)) - 1.0, places=12
        )

        partial = analyze.mann_whitney_u([1, 2, 3], [2, 3, 4])
        self.assertEqual(partial["u_a"], 2.0)
        self.assertEqual(partial["u_b"], 7.0)
        self.assertAlmostEqual(partial["p_value"], 0.36868826936178156, places=12)
        self.assertAlmostEqual(
            analyze.cliffs_delta([1, 2, 3], [2, 3, 4]), -5.0 / 9.0, places=12
        )

        identical = analyze.mann_whitney_u([5, 5, 5], [5, 5, 5])
        self.assertEqual(identical["u_a"], 4.5)
        self.assertEqual(identical["p_value"], 1.0)
        self.assertEqual(analyze.cliffs_delta([5, 5, 5], [5, 5, 5]), 0.0)

        with self.assertRaises(ValueError):
            analyze.mann_whitney_u([], [1.0])
        with self.assertRaises(ValueError):
            analyze.cliffs_delta([1.0], [])

    def test_holm_bonferroni_known_values(self):
        adjusted = analyze.holm_bonferroni([0.01, 0.04, 0.03, 0.2])
        expected = [0.04, 0.09, 0.09, 0.2]
        for got, want in zip(adjusted, expected):
            self.assertAlmostEqual(got, want, places=12)

        self.assertEqual(analyze.holm_bonferroni([]), [])
        self.assertEqual(analyze.holm_bonferroni([0.5]), [0.5])
        clamped = analyze.holm_bonferroni([0.6, 0.7])
        self.assertEqual(clamped, [1.0, 1.0])
        tied = analyze.holm_bonferroni([0.04, 0.04])
        self.assertAlmostEqual(tied[0], 0.08, places=12)
        self.assertAlmostEqual(tied[1], 0.08, places=12)
        with self.assertRaises(ValueError):
            analyze.holm_bonferroni([-0.1])
        with self.assertRaises(ValueError):
            analyze.holm_bonferroni([float("nan")])


class SessionAnalysisTests(unittest.TestCase):
    def test_filtering_statuses_missing_values_and_outputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            session = write_session(
                tmp_path / "session",
                sample_rows(),
                metadata={"session_id": "synthetic-session", "harness_version": "0.1.0"},
            )
            out = tmp_path / "analysis"
            result = analyze.analyze_session(
                session,
                out_dir=out,
                metrics=["fps_decoded", "frame_drop_pct"],
                bootstrap_resamples=200,
                seed=42,
            )
            self.assertEqual(result.source, "runs.json")
            self.assertEqual(result.total_rows, 9)
            self.assertEqual(result.selected_rows, 8)
            self.assertEqual(result.excluded_warmup_rows, 1)
            self.assertEqual(result.status_totals, {"failed": 1, "ok": 6, "timeout": 1})
            self.assertEqual(
                [(f.run_label, f.status) for f in result.failures],
                [("run-04", "failed"), ("run-05", "timeout")],
            )

            case_a = next(c for c in result.cases if c.case_name == "case_a")
            case_b = next(c for c in result.cases if c.case_name == "case_b")
            self.assertEqual((case_a.n_total, case_a.n_ok, case_a.n_failed_other), (5, 3, 2))
            self.assertEqual(case_a.warmup_rows_present, 1)
            self.assertEqual((case_b.n_total, case_b.n_ok, case_b.n_failed_other), (3, 3, 0))

            fps_a = metric_from(result, "case_a", "fps_decoded")
            self.assertEqual(fps_a.n, 3)
            self.assertEqual(fps_a.n_missing, 0)
            self.assertEqual(fps_a.median, 20.0)
            self.assertEqual(fps_a.q1, 15.0)
            self.assertEqual(fps_a.q3, 25.0)
            self.assertEqual(fps_a.iqr, 10.0)
            self.assertEqual(fps_a.mean, 20.0)
            self.assertAlmostEqual(fps_a.sd, 10.0, places=12)
            self.assertEqual((fps_a.minimum, fps_a.maximum), (10.0, 30.0))

            fps_b = metric_from(result, "case_b", "fps_decoded")
            self.assertEqual(fps_b.n, 2)
            self.assertEqual(fps_b.n_missing, 1)
            self.assertEqual(fps_b.median, 45.0)
            self.assertAlmostEqual(fps_b.sd, math.sqrt(50.0), places=12)
            self.assertIsNotNone(fps_b.ci95_median_low)

            drop_b = metric_from(result, "case_b", "frame_drop_pct")
            self.assertEqual(drop_b.n, 1)
            self.assertEqual(drop_b.n_missing, 2)
            self.assertEqual(drop_b.median, 5.0)
            self.assertIsNone(drop_b.sd)
            self.assertIsNone(drop_b.ci95_median_low)

            csv_path = out / "analysis.csv"
            md_path = out / "analysis-summary.md"
            self.assertTrue(csv_path.is_file())
            self.assertTrue(md_path.is_file())
            self.assertFalse((out / "comparisons.md").exists())
            csv_rows, fieldnames = read_csv_rows(csv_path)
            self.assertEqual(fieldnames, analyze.ANALYSIS_CSV_COLUMNS)
            self.assertEqual(len(csv_rows), 4)
            by_key = {(r["case_name"], r["metric"]): r for r in csv_rows}
            self.assertEqual(by_key[("case_a", "fps_decoded")]["n"], "3")
            self.assertAlmostEqual(
                float(by_key[("case_a", "fps_decoded")]["median"]), 20.0
            )
            self.assertEqual(by_key[("case_b", "frame_drop_pct")]["sd"], "")
            self.assertEqual(by_key[("case_b", "frame_drop_pct")]["ci95_median_low"], "")
            self.assertNotEqual(
                by_key[("case_b", "fps_decoded")]["ci95_median_low"], ""
            )

            md_text = md_path.read_text(encoding="utf-8")
            self.assertIn("synthetic-session", md_text)
            self.assertIn("## Status summary", md_text)
            self.assertIn("## Metric summaries", md_text)
            self.assertIn("Pseudo-replication", md_text)
            self.assertIn("Small n", md_text)
            self.assertIn("run-04", md_text)
            self.assertIn("simulated failed", md_text)
            self.assertIn("frame_drop_pct", md_text)
            self.assertIn("missing=2", md_text)

    def test_include_warmup_and_include_failed_flags(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            session = write_session(tmp_path / "session", sample_rows())
            result = analyze.analyze_session(
                session,
                out_dir=tmp_path / "out",
                metrics=["fps_decoded", "frame_drop_pct"],
                include_warmup=True,
                include_failed=True,
                bootstrap_resamples=100,
                seed=7,
            )
            self.assertEqual(result.selected_rows, 9)
            self.assertEqual(result.excluded_warmup_rows, 0)
            case_a = next(c for c in result.cases if c.case_name == "case_a")
            self.assertEqual(
                (case_a.n_total, case_a.n_ok, case_a.n_failed_other), (6, 4, 2)
            )
            fps_a = metric_from(result, "case_a", "fps_decoded")
            # warm-up 999, measured 10/20/30, failed 1000, timeout null
            self.assertEqual(fps_a.n, 5)
            self.assertEqual(fps_a.n_missing, 1)
            self.assertEqual(fps_a.median, 30.0)
            self.assertEqual(fps_a.minimum, 10.0)
            self.assertEqual(fps_a.maximum, 1000.0)
            self.assertEqual(len(result.failures), 2)
            md_text = (tmp_path / "out" / "analysis-summary.md").read_text(
                encoding="utf-8"
            )
            self.assertIn("warm-up rows included", md_text)
            self.assertIn("all statuses included", md_text)
            self.assertIn("Warm-up rows are included by request", md_text)

    def test_absent_metric_and_zero_ok_rows(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            rows = [
                make_row("case_x", 1, status="failed", fps_decoded=1.0),
                make_row("case_x", 2, status="missing_summary"),
            ]
            session = write_session(tmp_path / "session", rows)
            result = analyze.analyze_session(
                session,
                out_dir=tmp_path / "out",
                metrics=["fps_decoded", "does_not_exist"],
                bootstrap_resamples=50,
                seed=1,
            )
            case = result.cases[0]
            self.assertEqual((case.n_total, case.n_ok, case.n_failed_other), (2, 0, 2))
            fps = metric_from(result, "case_x", "fps_decoded")
            self.assertEqual((fps.n, fps.n_missing), (0, 0))
            absent = metric_from(result, "case_x", "does_not_exist")
            self.assertEqual((absent.n, absent.n_missing), (0, 0))
            csv_rows, _ = read_csv_rows(tmp_path / "out" / "analysis.csv")
            self.assertEqual(len(csv_rows), 2)
            self.assertEqual(csv_rows[0]["n"], "0")
            self.assertEqual(csv_rows[0]["median"], "")
            md_text = (tmp_path / "out" / "analysis-summary.md").read_text(
                encoding="utf-8"
            )
            self.assertIn("No finite values were available", md_text)
            self.assertIn("n/a", md_text)

    def test_missing_metric_counted_among_ok_rows(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            session = write_session(tmp_path / "session", sample_rows())
            result = analyze.analyze_session(
                session,
                out_dir=tmp_path / "out",
                metrics=["not_in_rows"],
                bootstrap_resamples=20,
                seed=1,
            )
            absent_a = metric_from(result, "case_a", "not_in_rows")
            absent_b = metric_from(result, "case_b", "not_in_rows")
            self.assertEqual((absent_a.n, absent_a.n_missing), (0, 3))
            self.assertEqual((absent_b.n, absent_b.n_missing), (0, 3))


class SourceAndErrorTests(unittest.TestCase):
    def test_jsonl_and_csv_sources_match_json(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            rows = sample_rows()
            json_session = write_session(tmp_path / "json_session", rows)

            jsonl_rows = [
                make_row("case_jsonl", i, fps_decoded=float(value))
                for i, value in enumerate((10.0, 20.0, 30.0), 1)
            ]
            jsonl_session = write_session(
                tmp_path / "jsonl_session", jsonl_rows, filename="runs.jsonl"
            )
            result = analyze.analyze_session(
                jsonl_session,
                out_dir=tmp_path / "jsonl_out",
                metrics=["fps_decoded"],
                bootstrap_resamples=50,
                seed=1,
            )
            self.assertEqual(result.source, "runs.jsonl")
            summary = metric_from(result, "case_jsonl", "fps_decoded")
            self.assertEqual((summary.n, summary.median, summary.mean), (3, 20.0, 20.0))

            csv_session = tmp_path / "csv_session"
            csv_session.mkdir()
            bench.write_runs_csv(csv_session / "runs.csv", rows)
            json_out = analyze.analyze_session(
                json_session,
                out_dir=tmp_path / "json_out",
                metrics=["fps_decoded", "frame_drop_pct"],
                bootstrap_resamples=100,
                seed=42,
            )
            csv_out = analyze.analyze_session(
                csv_session,
                out_dir=tmp_path / "csv_out",
                metrics=["fps_decoded", "frame_drop_pct"],
                bootstrap_resamples=100,
                seed=42,
            )
            self.assertEqual(json_out.source, "runs.json")
            self.assertEqual(csv_out.source, "runs.csv")
            self.assertEqual(
                (tmp_path / "json_out" / "analysis.csv").read_text(encoding="utf-8"),
                (tmp_path / "csv_out" / "analysis.csv").read_text(encoding="utf-8"),
            )
            self.assertEqual(json_out.status_totals, csv_out.status_totals)
            self.assertEqual(
                [(c.case_name, c.n_total, c.n_ok) for c in json_out.cases],
                [(c.case_name, c.n_total, c.n_ok) for c in csv_out.cases],
            )

    def test_errors_are_clear_and_exit_2(self):
        cases = []
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            missing = tmp_path / "no_such_session"
            cases.append(([str(missing)], "session directory not found"))

            empty_dir = tmp_path / "empty_dir"
            empty_dir.mkdir()
            cases.append(([str(empty_dir)], "no runs.json, runs.jsonl, or runs.csv"))

            empty_json = write_session(tmp_path / "empty_json", [])
            (empty_json / "runs.json").write_text("[]\n", encoding="utf-8")
            cases.append(([str(empty_json)], "contains no run rows"))

            bad_json = tmp_path / "bad_json"
            bad_json.mkdir()
            (bad_json / "runs.json").write_text("{not json", encoding="utf-8")
            cases.append(([str(bad_json)], "invalid JSON"))

            bad_row = write_session(
                tmp_path / "bad_row",
                [{"status": "ok", "warmup": False, "fps_decoded": 1.0}],
            )
            cases.append(([str(bad_row)], "missing a non-empty case_name"))

            warmup_only = write_session(
                tmp_path / "warmup_only",
                [make_row("case_w", warmup=True, fps_decoded=1.0)],
            )
            cases.append(
                ([str(warmup_only)], "no measured rows remain after excluding warm-up")
            )

            bad_csv = tmp_path / "bad_csv"
            bad_csv.mkdir()
            (bad_csv / "runs.csv").write_text("status,warmup\nok,false\n", encoding="utf-8")
            cases.append(([str(bad_csv)], "missing required case_name column"))

            good = write_session(
                tmp_path / "good",
                [make_row("case_a", 1, fps_decoded=1.0)],
            )
            out_file = tmp_path / "not_a_dir"
            out_file.write_text("x", encoding="utf-8")
            cases.append(
                ([str(good), "--out-dir", str(out_file)], "not a directory")
            )
            cases.append(
                ([str(good), "--metrics", "fps_decoded,,mean"], "--metrics")
            )
            cases.append(
                (
                    [str(good), "--compare", "case_a", "case_b"],
                    "--compare requires --compare-metric",
                )
            )
            cases.append(
                (
                    [
                        str(good),
                        "--compare-metric",
                        "fps_decoded",
                        "--compare",
                        "case_a",
                        "unknown",
                    ],
                    "unknown case",
                )
            )
            cases.append(
                (
                    [str(good), "--compare-metric", "fps_decoded", "--compare", "case_a", "case_a"],
                    "two distinct case names",
                )
            )

            for argv, expected in cases:
                with self.subTest(argv=argv, expected=expected):
                    stdout = io.StringIO()
                    stderr = io.StringIO()
                    with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(
                        stderr
                    ):
                        rc = analyze.main(argv)
                    self.assertEqual(rc, 2)
                    self.assertIn(expected, stderr.getvalue())

            with contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as context:
                    analyze.main([str(good), "--bootstrap", "0"])
            self.assertEqual(context.exception.code, 2)


class CliAndComparisonTests(unittest.TestCase):
    def test_cli_end_to_end_default_out_dir_and_formats(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            session = write_session(
                tmp_path / "session",
                sample_rows(),
                metadata={"session_id": "cli-session", "git_commit": "abc123"},
            )
            runs_before = (session / "runs.json").read_bytes()
            meta_before = (session / "metadata.json").read_bytes()

            stdout = io.StringIO()
            stderr = io.StringIO()
            with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
                rc = analyze.main(
                    [
                        str(session),
                        "--metrics",
                        "fps_decoded,frame_drop_pct",
                        "--bootstrap",
                        "300",
                        "--seed",
                        "20261228",
                    ]
                )
            self.assertEqual(rc, 0, stderr.getvalue())
            default_out = session / "analysis"
            self.assertTrue((default_out / "analysis-summary.md").is_file())
            self.assertTrue((default_out / "analysis.csv").is_file())
            self.assertFalse((default_out / "comparisons.md").exists())
            self.assertIn("Wrote 2 file(s)", stdout.getvalue())
            self.assertEqual((session / "runs.json").read_bytes(), runs_before)
            self.assertEqual((session / "metadata.json").read_bytes(), meta_before)

            md_text = (default_out / "analysis-summary.md").read_text(encoding="utf-8")
            self.assertIn("cli-session", md_text)
            self.assertIn("abc123", md_text)

            fmt_dir = tmp_path / "fmt_out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = analyze.main(
                    [
                        str(session),
                        "--out-dir",
                        str(fmt_dir),
                        "--metrics",
                        "fps_decoded",
                        "--format",
                        "csv",
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertTrue((fmt_dir / "analysis.csv").is_file())
            self.assertFalse((fmt_dir / "analysis-summary.md").exists())

            md_dir = tmp_path / "md_out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = analyze.main(
                    [
                        str(session),
                        "--out-dir",
                        str(md_dir),
                        "--metrics",
                        "fps_decoded",
                        "--format",
                        "md",
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertTrue((md_dir / "analysis-summary.md").is_file())
            self.assertFalse((md_dir / "analysis.csv").exists())

    def test_deterministic_outputs_and_metric_order_independence(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            rows = [
                make_row(
                    "case_a",
                    index,
                    fps_decoded=value,
                    frame_drop_pct=drop,
                )
                for index, (value, drop) in enumerate(
                    [
                        (10.5, 0.15),
                        (11.25, 0.25),
                        (9.75, 0.35),
                        (13.5, 0.05),
                        (12.0, 0.3),
                    ],
                    1,
                )
            ] + [
                make_row(
                    "case_b",
                    index,
                    fps_decoded=value,
                    frame_drop_pct=drop,
                )
                for index, (value, drop) in enumerate(
                    [
                        (9.9, 0.2),
                        (10.5, 0.3),
                        (11.1, 0.4),
                        (12.0, 0.1),
                        (10.8, 0.25),
                    ],
                    1,
                )
            ]
            session = write_session(tmp_path / "session", rows)
            out_one = tmp_path / "out_one"
            out_two = tmp_path / "out_two"
            out_rev = tmp_path / "out_rev"
            metrics = ["fps_decoded", "frame_drop_pct"]
            analyze.analyze_session(
                session,
                out_dir=out_one,
                metrics=metrics,
                bootstrap_resamples=500,
                seed=20261228,
            )
            analyze.analyze_session(
                session,
                out_dir=out_two,
                metrics=list(reversed(metrics)),
                bootstrap_resamples=500,
                seed=20261228,
            )
            analyze.analyze_session(
                session,
                out_dir=out_rev,
                metrics=metrics,
                bootstrap_resamples=500,
                seed=20261228,
            )
            self.assertEqual(
                (out_one / "analysis-summary.md").read_bytes(),
                (out_rev / "analysis-summary.md").read_bytes(),
            )
            self.assertEqual(
                (out_one / "analysis.csv").read_bytes(),
                (out_rev / "analysis.csv").read_bytes(),
            )
            rows_one, _ = read_csv_rows(out_one / "analysis.csv")
            rows_two, _ = read_csv_rows(out_two / "analysis.csv")
            map_one = {(r["case_name"], r["metric"]): r for r in rows_one}
            map_two = {(r["case_name"], r["metric"]): r for r in rows_two}
            self.assertEqual(set(map_one), set(map_two))
            for key in map_one:
                self.assertEqual(map_one[key], map_two[key], key)

    def test_cli_include_flags_and_compare_pair(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            rows = [
                make_row("case_a", i, fps_decoded=float(value))
                for i, value in enumerate([10.0, 11.0, 12.0, 13.0], 1)
            ]
            rows += [
                make_row("case_b", i, fps_decoded=float(value))
                for i, value in enumerate([100.0, 101.0, 102.0, 103.0], 1)
            ]
            rows.append(make_row("case_a", 5, status="failed", fps_decoded=999.0))
            session = write_session(tmp_path / "session", rows)
            out = tmp_path / "out"
            stderr = io.StringIO()
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(
                stderr
            ):
                rc = analyze.main(
                    [
                        str(session),
                        "--out-dir",
                        str(out),
                        "--metrics",
                        "fps_decoded",
                        "--bootstrap",
                        "100",
                        "--include-failed",
                        "--compare-metric",
                        "fps_decoded",
                        "--compare",
                        "case_a",
                        "case_b",
                        "--format",
                        "csv",
                    ]
                )
            self.assertEqual(rc, 0, stderr.getvalue())
            self.assertTrue((out / "analysis.csv").is_file())
            self.assertFalse((out / "analysis-summary.md").exists())
            self.assertTrue((out / "comparisons.md").is_file())
            csv_rows, _ = read_csv_rows(out / "analysis.csv")
            case_a = next(row for row in csv_rows if row["case_name"] == "case_a")
            self.assertEqual(case_a["n"], "5")
            text = (out / "comparisons.md").read_text(encoding="utf-8")
            self.assertIn("explicit pair: case_a vs case_b", text)
            self.assertIn("all selected statuses", text)
            self.assertIn("| case_a | case_b |", text)

    def test_compare_all_pairs_holm_and_skips(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            rows = [
                make_row("case_a", i, fps_decoded=float(value))
                for i, value in enumerate([10.0, 11.0, 12.0, 13.0], 1)
            ]
            rows += [
                make_row("case_b", i, fps_decoded=float(value))
                for i, value in enumerate([100.0, 101.0, 102.0, 103.0], 1)
            ]
            # Failed row must not enter default comparison values.
            rows.append(make_row("case_b", 5, status="failed", fps_decoded=999.0))
            rows.append(make_row("case_c", warmup=True, fps_decoded=999.0))
            rows += [
                make_row("case_c", i, fps_decoded=float(value))
                for i, value in enumerate([50.0, 51.0], 1)
            ]
            session = write_session(tmp_path / "session", rows)
            out = tmp_path / "out"
            result = analyze.analyze_session(
                session,
                out_dir=out,
                metrics=["fps_decoded"],
                bootstrap_resamples=50,
                seed=1,
                compare_metric="fps_decoded",
            )
            report = result.comparisons
            self.assertIsNotNone(report)
            assert report is not None
            self.assertEqual(len(report.tested), 1)
            self.assertEqual(len(report.skipped), 2)
            pair = report.tested[0]
            self.assertEqual((pair.case_a, pair.case_b), ("case_a", "case_b"))
            self.assertEqual((pair.n_a, pair.n_b), (4, 4))
            self.assertEqual(pair.u_a, 0.0)
            self.assertEqual(pair.cliff_delta, -1.0)
            self.assertAlmostEqual(pair.p_raw, 0.030382821976577507, places=12)
            self.assertAlmostEqual(pair.p_holm, pair.p_raw, places=12)
            self.assertTrue(pair.significant)
            reason_text = " ".join(item.reason for item in report.skipped)
            self.assertIn("n >= 3", reason_text)

            comp_path = out / "comparisons.md"
            self.assertTrue(comp_path.is_file())
            text = comp_path.read_text(encoding="utf-8")
            self.assertIn("Mann-Whitney U", text)
            self.assertIn("Cliff's delta", text)
            self.assertIn("Holm-Bonferroni", text)
            self.assertIn("exploratory", text.lower())
            self.assertIn("case_a", text)
            self.assertIn("case_c", text)
            self.assertIn("-1.0000", text)
            self.assertIn("| yes |", text)

    def test_compare_three_eligible_cases_holm_and_explicit_pair(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            rows = []
            datasets = {
                "case_a": [10.0, 12.0, 14.0, 16.0],
                "case_b": [11.0, 13.0, 15.0, 17.0],
                "case_c": [13.0, 17.0, 19.0, 25.0],
            }
            for case_name, values in datasets.items():
                rows.extend(
                    make_row(case_name, i, fps_decoded=value)
                    for i, value in enumerate(values, 1)
                )
            session = write_session(tmp_path / "session", rows)
            result = analyze.analyze_session(
                session,
                out_dir=tmp_path / "out",
                metrics=["fps_decoded"],
                bootstrap_resamples=20,
                seed=1,
                compare_metric="fps_decoded",
            )
            report = result.comparisons
            assert report is not None
            self.assertEqual(len(report.tested), 3)
            self.assertEqual(len(report.skipped), 0)
            raw = [item.p_raw for item in report.tested]
            adjusted = analyze.holm_bonferroni(raw)
            for item, want in zip(report.tested, adjusted):
                self.assertAlmostEqual(item.p_holm, want, places=12)
                self.assertGreaterEqual(item.p_holm, item.p_raw)
                self.assertEqual(item.significant, item.p_holm <= analyze.ALPHA)
            by_raw = sorted(zip(raw, adjusted))
            for (_, adj_a), (_, adj_b) in zip(by_raw, by_raw[1:]):
                self.assertLessEqual(adj_a, adj_b + 1e-12)

            explicit = analyze.analyze_session(
                session,
                out_dir=tmp_path / "out_explicit",
                metrics=["fps_decoded"],
                bootstrap_resamples=20,
                seed=1,
                compare_metric="fps_decoded",
                compare_pair=("case_b", "case_a"),
            )
            exp_report = explicit.comparisons
            self.assertIsNotNone(exp_report)
            assert exp_report is not None
            self.assertEqual(len(exp_report.tested), 1)
            self.assertEqual(exp_report.tested[0].case_a, "case_b")
            self.assertEqual(exp_report.tested[0].case_b, "case_a")
            self.assertEqual(exp_report.tested[0].cliff_delta, 0.25)
            self.assertEqual(exp_report.skipped, ())

            small_rows = [
                make_row("case_a", i, fps_decoded=float(value))
                for i, value in enumerate([10.0, 11.0, 12.0, 13.0], 1)
            ] + [
                make_row("case_c", i, fps_decoded=float(value))
                for i, value in enumerate([50.0, 51.0], 1)
            ]
            small_session = write_session(tmp_path / "small_session", small_rows)
            skipped = analyze.analyze_session(
                small_session,
                out_dir=tmp_path / "out_skip",
                metrics=["fps_decoded"],
                bootstrap_resamples=20,
                seed=1,
                compare_metric="fps_decoded",
                compare_pair=("case_a", "case_c"),
            )
            skip_report = skipped.comparisons
            self.assertIsNotNone(skip_report)
            assert skip_report is not None
            self.assertEqual(len(skip_report.tested), 0)
            self.assertEqual(len(skip_report.skipped), 1)
            self.assertEqual(skip_report.skipped[0].n_b, 2)
            self.assertIn("n >= 3", skip_report.skipped[0].reason)
            skip_text = (tmp_path / "out_skip" / "comparisons.md").read_text(
                encoding="utf-8"
            )
            self.assertIn("No pairs met the eligibility threshold.", skip_text)
            self.assertIn("n >= 3", skip_text)

            explicit_skip = analyze.analyze_session(
                session,
                out_dir=tmp_path / "out_explicit_skip",
                metrics=["fps_decoded"],
                bootstrap_resamples=20,
                seed=1,
                compare_metric="does_not_exist",
                compare_pair=("case_a", "case_c"),
            )
            self.assertIsNotNone(explicit_skip.comparisons)
            assert explicit_skip.comparisons is not None
            self.assertEqual(len(explicit_skip.comparisons.tested), 0)
            self.assertEqual(len(explicit_skip.comparisons.skipped), 1)


if __name__ == "__main__":
    unittest.main()
