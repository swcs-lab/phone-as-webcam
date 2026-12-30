#!/usr/bin/env python3
"""Benchmark harness for phone-as-webcam host sessions.

Runs a JSON-described matrix of host sessions, parses the host summary written
by ``--dump <run_dir>/summary.txt`` (with a stdout fallback), derives metrics,
and writes reproducible CSV/JSON/JSONL/Markdown artifacts.

Standard library only; Python 3.10+ (validated on Python 3.13).
"""

from __future__ import annotations

import argparse
import copy
import ctypes
import csv
import datetime as dt
import json
import math
import os
import platform
import re
import shlex
import signal
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any

HARNESS_VERSION = "0.1.0"

REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT_DIR = Path(__file__).resolve().parent

DEFAULT_HOST_CMD = ["cargo", "run", "-p", "phone-as-webcam-host", "--"]
DEFAULT_OUT_DIR = "results"
DEFAULT_WARMUP_SECONDS = 30
DEFAULT_WARMUP_RUNS = 1
DEFAULT_DURATION_SECONDS = 60
DEFAULT_REPEATS = 1
DEFAULT_TIMEOUT_MARGIN_SECONDS = 60
DEFAULT_PHONE_ADB_CMD = ["adb"]
DEFAULT_PHONE_ADB_SERIAL_ENV = "PAW_BENCH_ADB_SERIAL"
DEFAULT_PHONE_INTERVAL_SECONDS = 5.0
MIN_PHONE_INTERVAL_SECONDS = 0.1
ADB_SAMPLE_TIMEOUT_SECONDS = 5.0
DEFAULT_HOST_INTERVAL_SECONDS = 1.0
MIN_HOST_INTERVAL_SECONDS = 0.1
CARGO_WRAPPER_WARNING = (
    "host_cmd launches cargo; use a prebuilt host binary for accurate "
    "process-tree resource metrics or ensure child processes are included"
)

TOP_LEVEL_KEYS = {
    "host_cmd",
    "connect",
    "out_dir",
    "warmup_seconds",
    "warmup_runs",
    "duration_seconds",
    "repeats",
    "metadata",
    "cases",
    "timeout_margin_seconds",
    "env",
    "phone_sampling",
    "host_sampling",
    "profile_latency",
}

PHONE_SAMPLING_KEYS = {
    "enabled",
    "adb_cmd",
    "adb_serial_env",
    "interval_seconds",
}

HOST_SAMPLING_KEYS = {
    "enabled",
    "interval_seconds",
}

CASE_KEYS = {
    "name",
    "repeats",
    "duration",
    "duration_seconds",
    "warmup_seconds",
    "warmup_runs",
    "codec",
    "width",
    "height",
    "fps",
    "audio",
    "video_sink",
    "video_decoder",
    "decoder",
    "audio_output",
    "extra_args",
    "tags",
    "env",
    "connect",
    "metadata",
    "profile_latency",
}

REQUIRED_CASE_FACTORS = (
    "codec",
    "width",
    "height",
    "fps",
    "audio",
    "video_sink",
    "video_decoder",
    "decoder",
    "audio_output",
)

VALID_CODECS = (1, 2)
VALID_VIDEO_SINKS = ("none", "shm")
VALID_VIDEO_DECODERS = ("auto", "hardware", "software", "hw", "sw")
VALID_DECODERS = ("native", "null")

RESERVED_EXTRA_FLAGS = {
    "--connect",
    "--width",
    "--height",
    "--fps",
    "--codec",
    "--audio",
    "--seconds",
    "--dump",
    "--video-sink",
    "--decoder",
    "--video-decoder",
    "--audio-output",
    "--passcode",
    "--profile-latency",
    "--help",
    "-h",
}

CASE_NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")
CONNECT_RE = re.compile(r"^(?:\[[0-9A-Fa-f:.]+\]|[^:\s/\\]+):(\d{1,5})$")
ENV_VAR_NAME_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*$")

PHONE_SAMPLE_CSV_COLUMNS = [
    "timestamp_utc",
    "elapsed_seconds",
    "level_pct",
    "temperature_c",
    "status",
    "ac_powered",
    "usb_powered",
    "wireless_powered",
    "voltage_mv",
    "error",
]

PHONE_METRIC_KEYS = (
    "phone_battery_start_pct",
    "phone_battery_end_pct",
    "phone_battery_delta_pct",
    "phone_battery_trend_pct_per_min",
    "phone_temp_start_c",
    "phone_temp_end_c",
    "phone_temp_delta_c",
    "phone_temp_max_c",
    "phone_sample_count",
    "phone_sampler_error",
)

HOST_SAMPLE_CSV_COLUMNS = [
    "timestamp_utc",
    "elapsed_seconds",
    "cpu_pct",
    "rss_mb",
    "process_count",
    "error",
]

HOST_METRIC_KEYS = (
    "host_cpu_pct_mean",
    "host_cpu_pct_max",
    "host_cpu_time_total_s",
    "host_rss_mb_mean",
    "host_rss_mb_peak",
    "host_sample_count",
    "host_sampler_warning",
    "host_sampler_error",
)

# Host-side per-frame latency stages emitted by the host profiler summary.
LATENCY_STAGES = (
    "rx_to_enqueue",
    "queue_wait",
    "worker_prep",
    "decode",
    "decode_to_handoff",
    "sink_wait",
    "publish",
    "rx_to_decode",
    "rx_to_publish",
)

LATENCY_STAGE_METRIC_SUFFIXES = ("n", "p50", "p95", "p99", "mean", "max")

LATENCY_STARTUP_KEYS = (
    "connect_to_first_rx_ms",
    "handshake_to_first_rx_ms",
    "connect_to_first_decode_ms",
    "handshake_to_first_decode_ms",
    "connect_to_first_publish_ms",
    "handshake_to_first_publish_ms",
)

# Stable host-side latency block: always present in row/CSV data (null/blank
# when profiling is disabled, absent from the summary, or the summary is
# missing). Stage metric columns are milliseconds except `_n`.
LATENCY_COLUMNS = [
    "latency_enabled",
    "latency_frames",
    "latency_epochs",
    *[
        f"latency_{stage}_{suffix}"
        for stage in LATENCY_STAGES
        for suffix in LATENCY_STAGE_METRIC_SUFFIXES
    ],
    *[f"latency_{key}" for key in LATENCY_STARTUP_KEYS],
]

# Column order for runs.csv (dynamic metadata columns are appended).
CSV_BASE_COLUMNS = [
    "harness_version",
    "case_name",
    "case_order",
    "run_label",
    "run_index",
    "run_order",
    "warmup",
    "started_utc",
    "finished_utc",
    "elapsed_seconds",
    "requested_duration_seconds",
    "exit_code",
    "status",
    "error",
    "summary_source",
    "stop_reason",
    "selected_format",
    "selected_width",
    "selected_height",
    "selected_fps",
    "selected_codec",
    "selected_audio_enable",
    "connect",
    "codec",
    "width",
    "height",
    "fps",
    "audio",
    "video_sink",
    "video_decoder",
    "decoder",
    "audio_output",
    "profile_latency",
    "tags",
    "rx_frames",
    "rx_bytes",
    "video_rx",
    "video_config_rx",
    "audio_rx",
    "control_rx",
    "unknown_rx",
    "video_processed",
    "video_decoded",
    "video_skipped",
    "video_dropped_acks",
    "video_epoch_resets",
    "video_decode_errors",
    "video_published",
    "video_dropped_sink",
    "video_publish_errors",
    "video_sink_name",
    "video_sink_resizes",
    "queue_max_bytes",
    "queue_dropped_frames",
    "queue_overflow_events",
    "audio_processed",
    "audio_decoded",
    "audio_samples",
    "audio_bytes",
    "audio_dropped",
    "audio_decode_errors",
    "audio_output_device",
    "audio_output_format",
    "audio_output_rate",
    "audio_output_channels",
    "audio_output_frames",
    "audio_output_audio_frames",
    "audio_output_prefill_frames",
    "audio_output_underruns",
    "audio_output_trimmed_samples",
    "audio_output_trims",
    "audio_output_queue_pushed",
    "audio_output_queue_dropped",
    "audio_output_stream_errors",
    "audio_output_stream_error",
    "tx_sent_frames",
    "tx_sent_bytes",
    "acks_sent",
    "challenge_replies",
    "tx_error",
    "phone_battery_last",
    "phone_sampling_enabled",
    *PHONE_METRIC_KEYS,
    "host_sampling_enabled",
    *HOST_METRIC_KEYS,
    "worker_errors",
    # Host-side latency profile columns (stable block; blank when absent).
    *LATENCY_COLUMNS,
    "fps_decoded",
    "fps_published",
    "frame_drop_pct",
    "sink_drop_pct",
    "decode_error_pct",
    "bitrate_kbps",
]

# Keys always present in a row (null when the summary is missing).
REQUIRED_NULL_KEYS = [
    "stop_reason",
    "selected_format",
    "selected_width",
    "selected_height",
    "selected_fps",
    "selected_codec",
    "selected_audio_enable",
    "rx_frames",
    "rx_bytes",
    "video_rx",
    "video_config_rx",
    "audio_rx",
    "control_rx",
    "video_processed",
    "video_decoded",
    "video_skipped",
    "video_dropped_acks",
    "video_epoch_resets",
    "video_decode_errors",
    "video_published",
    "video_dropped_sink",
    "video_publish_errors",
    "queue_dropped_frames",
    "queue_overflow_events",
    "audio_decoded",
    "audio_samples",
    "audio_dropped",
    "audio_decode_errors",
    "fps_decoded",
    "fps_published",
    "frame_drop_pct",
    "sink_drop_pct",
    "decode_error_pct",
    "bitrate_kbps",
    *PHONE_METRIC_KEYS,
    *HOST_METRIC_KEYS,
    *LATENCY_COLUMNS,
]

# ---------------------------------------------------------------------------
# Errors, filesystem helpers, small validators
# ---------------------------------------------------------------------------


class ConfigError(ValueError):
    """Raised for invalid benchmark configuration or CLI filters."""


def utc_now_iso() -> str:
    return (
        dt.datetime.now(dt.timezone.utc)
        .isoformat(timespec="milliseconds")
        .replace("+00:00", "Z")
    )


def _write_text(path: Path, text: str) -> None:
    with open(path, "w", encoding="utf-8", newline="\n") as handle:
        handle.write(text)


def _read_text(path: Path) -> str:
    with open(path, "r", encoding="utf-8", errors="replace") as handle:
        return handle.read()


def _is_int(value: Any) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _is_number(value: Any) -> bool:
    return (
        isinstance(value, (int, float))
        and not isinstance(value, bool)
        and math.isfinite(float(value))
    )


def _require_str(value: Any, where: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ConfigError(f"{where} must be a non-empty string")
    if "\x00" in value or "\n" in value or "\r" in value:
        raise ConfigError(f"{where} must be a single-line string without NUL characters")
    return value


# ---------------------------------------------------------------------------
# Configuration validation
# ---------------------------------------------------------------------------


def _reject_passcode_keys(value: Any, where: str) -> None:
    if isinstance(value, dict):
        for key, child in value.items():
            if "passcode" in str(key).lower():
                raise ConfigError(
                    f"{where}.{key}: passcode fields are not allowed; "
                    "the harness never stores passcodes"
                )
            _reject_passcode_keys(child, f"{where}.{key}")
    elif isinstance(value, list):
        for index, child in enumerate(value):
            _reject_passcode_keys(child, f"{where}[{index}]")


def _split_command_string(raw: str, where: str) -> list[str]:
    try:
        if os.name == "nt":
            tokens = shlex.split(raw, posix=False)
            cleaned = []
            for token in tokens:
                if len(token) >= 2 and token[0] == token[-1] and token[0] in "\"'":
                    token = token[1:-1]
                cleaned.append(token)
            return cleaned
        return shlex.split(raw, posix=True)
    except ValueError as exc:
        raise ConfigError(f"{where}: invalid command/argument string: {exc}") from exc


def _validate_str_list(value: Any, where: str) -> list[str]:
    if isinstance(value, str):
        tokens = _split_command_string(value, where)
    elif isinstance(value, list):
        tokens = value
    else:
        raise ConfigError(f"{where} must be a list of strings or a string")
    result = []
    for index, token in enumerate(tokens):
        if not isinstance(token, str) or not token:
            raise ConfigError(f"{where}[{index}] must be a non-empty string")
        if "\x00" in token or "\n" in token or "\r" in token:
            raise ConfigError(f"{where}[{index}] contains a NUL or newline")
        result.append(token)
    return result


def _validate_command(value: Any, where: str) -> list[str]:
    if isinstance(value, str):
        tokens = _split_command_string(value, where)
    elif isinstance(value, list):
        tokens = value
    else:
        raise ConfigError(f"{where} must be a non-empty string or list of strings")
    if not tokens:
        raise ConfigError(f"{where} must not be empty")
    result = []
    for index, token in enumerate(tokens):
        if not isinstance(token, str) or not token:
            raise ConfigError(f"{where}[{index}] must be a non-empty string")
        if "\x00" in token or "\n" in token or "\r" in token:
            raise ConfigError(f"{where}[{index}] contains a NUL or newline")
        result.append(token)
    return result


def _validate_host_cmd(value: Any) -> list[str]:
    return _validate_command(value, "config.host_cmd")


def _validate_phone_sampling(value: Any, where: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ConfigError(f"{where} must be a JSON object")
    for key in value:
        if not isinstance(key, str) or not key:
            raise ConfigError(f"{where}: keys must be non-empty strings")
        lower = key.lower()
        if lower != "adb_serial_env" and "serial" in lower:
            raise ConfigError(
                f"{where}.{key}: device serial values are not allowed in config; "
                f"set {where}.adb_serial_env to the NAME of an environment variable instead"
            )
    unknown = sorted(set(value) - PHONE_SAMPLING_KEYS)
    if unknown:
        raise ConfigError(f"{where}: unknown field(s): {', '.join(unknown)}")

    enabled = value.get("enabled", False)
    if not isinstance(enabled, bool):
        raise ConfigError(
            f"{where}.enabled must be a boolean (true/false); got {enabled!r}"
        )

    adb_cmd = _validate_command(
        value.get("adb_cmd", list(DEFAULT_PHONE_ADB_CMD)), f"{where}.adb_cmd"
    )
    for token in adb_cmd:
        if token in ("-s", "--serial") or token.startswith("-s") or token.startswith("--serial="):
            raise ConfigError(
                f"{where}.adb_cmd must not embed a device serial ({token!r}); "
                "use adb_serial_env to name an environment variable instead"
            )

    adb_serial_env = value.get("adb_serial_env", DEFAULT_PHONE_ADB_SERIAL_ENV)
    if not isinstance(adb_serial_env, str) or not adb_serial_env:
        raise ConfigError(
            f"{where}.adb_serial_env must be a non-empty environment variable name"
        )
    if (
        "\x00" in adb_serial_env
        or "\n" in adb_serial_env
        or "\r" in adb_serial_env
        or not ENV_VAR_NAME_RE.match(adb_serial_env)
    ):
        raise ConfigError(
            f"{where}.adb_serial_env must match {ENV_VAR_NAME_RE.pattern}; "
            f"got {adb_serial_env!r}"
        )

    interval_seconds = value.get("interval_seconds", DEFAULT_PHONE_INTERVAL_SECONDS)
    if (
        not _is_number(interval_seconds)
        or float(interval_seconds) < MIN_PHONE_INTERVAL_SECONDS
    ):
        raise ConfigError(
            f"{where}.interval_seconds must be a finite number >= "
            f"{MIN_PHONE_INTERVAL_SECONDS}; got {interval_seconds!r}"
        )

    return {
        "enabled": enabled,
        "adb_cmd": adb_cmd,
        "adb_serial_env": adb_serial_env,
        "interval_seconds": float(interval_seconds),
    }


def _validate_host_sampling(value: Any, where: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ConfigError(f"{where} must be a JSON object")
    for key in value:
        if not isinstance(key, str) or not key:
            raise ConfigError(f"{where}: keys must be non-empty strings")
    unknown = sorted(set(value) - HOST_SAMPLING_KEYS)
    if unknown:
        raise ConfigError(f"{where}: unknown field(s): {', '.join(unknown)}")

    enabled = value.get("enabled", False)
    if not isinstance(enabled, bool):
        raise ConfigError(
            f"{where}.enabled must be a boolean (true/false); got {enabled!r}"
        )

    interval_seconds = value.get(
        "interval_seconds", DEFAULT_HOST_INTERVAL_SECONDS
    )
    if (
        not _is_number(interval_seconds)
        or float(interval_seconds) < MIN_HOST_INTERVAL_SECONDS
    ):
        raise ConfigError(
            f"{where}.interval_seconds must be a finite number >= "
            f"{MIN_HOST_INTERVAL_SECONDS}; got {interval_seconds!r}"
        )

    return {
        "enabled": enabled,
        "interval_seconds": float(interval_seconds),
    }


def _validate_connect(value: Any, where: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ConfigError(f"{where} must be a non-empty 'host:port' string")
    if "\x00" in value or "\n" in value or "\r" in value:
        raise ConfigError(f"{where} must be a single-line string")
    match = CONNECT_RE.match(value)
    if not match:
        raise ConfigError(
            f"{where} must be 'host:port' (for example 127.0.0.1:14699); got {value!r}"
        )
    port = int(match.group(1))
    if port < 1 or port > 65535:
        raise ConfigError(f"{where} port must be in 1..65535; got {port}")
    return value


def _validate_env(value: Any, where: str) -> dict[str, str]:
    if not isinstance(value, dict):
        raise ConfigError(f"{where} must be a JSON object mapping names to strings")
    result: dict[str, str] = {}
    for key, child in value.items():
        if not isinstance(key, str) or not key or "=" in key:
            raise ConfigError(f"{where}: environment variable names must be non-empty strings without '='")
        if not isinstance(child, str):
            raise ConfigError(f"{where}.{key} must be a string value")
        if "\x00" in child:
            raise ConfigError(f"{where}.{key} must not contain NUL")
        result[key] = child
    return result


def _validate_metadata(value: Any, where: str) -> dict[str, Any]:
    if not isinstance(value, dict):
        raise ConfigError(f"{where} must be a JSON object")
    try:
        json.dumps(value, allow_nan=False)
    except (TypeError, ValueError) as exc:
        raise ConfigError(f"{where} must be JSON-serializable with finite numbers: {exc}") from exc
    return copy.deepcopy(value)


def _validate_extra_args(value: Any, where: str) -> list[str]:
    tokens = _validate_str_list(value, where)
    for token in tokens:
        flag = token.split("=", 1)[0]
        if flag.startswith("--passcode"):
            raise ConfigError(
                f"{where}: --passcode is not allowed; the harness never stores passcodes"
            )
        if flag in RESERVED_EXTRA_FLAGS:
            raise ConfigError(
                f"{where}: extra_args must not override harness-managed flag {flag!r}"
            )
    return tokens


def _validate_tags(value: Any, where: str) -> list[str]:
    if not isinstance(value, list):
        raise ConfigError(f"{where} must be a list of strings")
    result = []
    for index, tag in enumerate(value):
        if not isinstance(tag, str) or not tag:
            raise ConfigError(f"{where}[{index}] must be a non-empty string")
        if "\x00" in tag or "\n" in tag or "\r" in tag:
            raise ConfigError(f"{where}[{index}] contains a NUL or newline")
        result.append(tag)
    return result


def _validate_positive_int(value: Any, where: str, minimum: int = 1) -> int:
    if not _is_int(value) or value < minimum:
        raise ConfigError(f"{where} must be an integer >= {minimum}; got {value!r}")
    return value


def _validate_fps(value: Any, where: str) -> int | float:
    if not _is_number(value) or float(value) < 1.0:
        raise ConfigError(f"{where} must be a finite number >= 1")
    return value


def _validate_audio(value: Any, where: str) -> int:
    if isinstance(value, bool):
        return int(value)
    if not _is_int(value) or value not in (0, 1):
        raise ConfigError(f"{where} must be 0 or 1; got {value!r}")
    return value


def validate_config(raw: Any) -> dict[str, Any]:
    """Validate and normalize a parsed JSON config object."""
    if not isinstance(raw, dict):
        raise ConfigError("config root must be a JSON object")

    _reject_passcode_keys(raw, "config")

    unknown_top = sorted(set(raw) - TOP_LEVEL_KEYS)
    if unknown_top:
        raise ConfigError(f"config: unknown top-level field(s): {', '.join(unknown_top)}")

    if "cases" not in raw:
        raise ConfigError("config: missing required field 'cases'")
    raw_cases = raw["cases"]
    if not isinstance(raw_cases, list) or not raw_cases:
        raise ConfigError("config.cases must be a non-empty list")

    host_cmd = _validate_host_cmd(raw.get("host_cmd", DEFAULT_HOST_CMD))
    connect_top = None
    if "connect" in raw and raw["connect"] is not None:
        connect_top = _validate_connect(raw["connect"], "config.connect")

    out_dir = _require_str(raw.get("out_dir", DEFAULT_OUT_DIR), "config.out_dir")

    warmup_seconds = _validate_positive_int(
        raw.get("warmup_seconds", DEFAULT_WARMUP_SECONDS), "config.warmup_seconds", 0
    )
    warmup_runs = _validate_positive_int(
        raw.get("warmup_runs", DEFAULT_WARMUP_RUNS), "config.warmup_runs", 0
    )
    duration_seconds = _validate_positive_int(
        raw.get("duration_seconds", DEFAULT_DURATION_SECONDS), "config.duration_seconds", 1
    )
    repeats = _validate_positive_int(raw.get("repeats", DEFAULT_REPEATS), "config.repeats", 1)

    margin = raw.get("timeout_margin_seconds", DEFAULT_TIMEOUT_MARGIN_SECONDS)
    if not _is_number(margin) or float(margin) < 0:
        raise ConfigError(
            "config.timeout_margin_seconds must be a finite number >= 0; "
            f"got {margin!r}"
        )

    metadata = _validate_metadata(raw.get("metadata", {}), "config.metadata")
    env = _validate_env(raw.get("env", {}), "config.env")
    phone_sampling = _validate_phone_sampling(
        raw.get("phone_sampling", {}), "config.phone_sampling"
    )
    host_sampling = _validate_host_sampling(
        raw.get("host_sampling", {}), "config.host_sampling"
    )
    profile_latency = raw.get("profile_latency", False)
    if not isinstance(profile_latency, bool):
        raise ConfigError(
            "config.profile_latency must be a boolean (true/false); "
            f"got {profile_latency!r}"
        )

    cases = []
    seen_names: set[str] = set()
    for index, raw_case in enumerate(raw_cases):
        where = f"config.cases[{index}]"
        if not isinstance(raw_case, dict):
            raise ConfigError(f"{where} must be a JSON object")
        if "name" not in raw_case:
            raise ConfigError(f"{where}: missing required field 'name'")
        name = raw_case["name"]
        if not isinstance(name, str) or not CASE_NAME_RE.match(name):
            raise ConfigError(
                f"{where}.name must match {CASE_NAME_RE.pattern} "
                "(letters, digits, '.', '_', '-', max 64 chars)"
            )
        where = f"{where} ({name})"
        if name in seen_names:
            raise ConfigError(f"{where}: duplicate case name {name!r}")
        seen_names.add(name)

        unknown_case = sorted(set(raw_case) - CASE_KEYS)
        if unknown_case:
            raise ConfigError(f"{where}: unknown field(s): {', '.join(unknown_case)}")

        for factor in REQUIRED_CASE_FACTORS:
            if factor not in raw_case:
                raise ConfigError(f"{where}: missing required field {factor!r}")

        case_connect = (
            _validate_connect(raw_case["connect"], f"{where}.connect")
            if raw_case.get("connect") is not None
            else connect_top
        )
        if case_connect is None:
            raise ConfigError(f"{where}: connect is required (set top-level or per-case connect)")

        codec = raw_case["codec"]
        if not _is_int(codec) or codec not in VALID_CODECS:
            raise ConfigError(f"{where}.codec must be 1 (H.264) or 2 (HEVC); got {codec!r}")
        width = _validate_positive_int(raw_case["width"], f"{where}.width", 1)
        height = _validate_positive_int(raw_case["height"], f"{where}.height", 1)
        fps = _validate_fps(raw_case["fps"], f"{where}.fps")
        audio = _validate_audio(raw_case["audio"], f"{where}.audio")

        video_sink = raw_case["video_sink"]
        if video_sink not in VALID_VIDEO_SINKS:
            raise ConfigError(
                f"{where}.video_sink must be one of {list(VALID_VIDEO_SINKS)}; got {video_sink!r}"
            )
        video_decoder = raw_case["video_decoder"]
        if video_decoder not in VALID_VIDEO_DECODERS:
            raise ConfigError(
                f"{where}.video_decoder must be one of {list(VALID_VIDEO_DECODERS)}; "
                f"got {video_decoder!r}"
            )
        decoder = raw_case["decoder"]
        if decoder not in VALID_DECODERS:
            raise ConfigError(
                f"{where}.decoder must be one of {list(VALID_DECODERS)}; got {decoder!r}"
            )
        audio_output = _require_str(raw_case["audio_output"], f"{where}.audio_output")

        case_repeats = _validate_positive_int(
            raw_case.get("repeats", repeats), f"{where}.repeats", 1
        )

        if "duration" in raw_case and "duration_seconds" in raw_case:
            raise ConfigError(
                f"{where}: specify only one of 'duration' or 'duration_seconds'"
            )
        if "duration" in raw_case:
            case_duration = _validate_positive_int(
                raw_case["duration"], f"{where}.duration", 1
            )
        else:
            case_duration = _validate_positive_int(
                raw_case.get("duration_seconds", duration_seconds),
                f"{where}.duration_seconds",
                1,
            )

        case_warmup_runs = _validate_positive_int(
            raw_case.get("warmup_runs", warmup_runs), f"{where}.warmup_runs", 0
        )
        case_warmup_seconds = _validate_positive_int(
            raw_case.get("warmup_seconds", warmup_seconds),
            f"{where}.warmup_seconds",
            0,
        )
        if case_warmup_runs > 0 and case_warmup_seconds < 1:
            raise ConfigError(
                f"{where}: warmup_seconds must be >= 1 when warmup_runs > 0 "
                "(set warmup_runs to 0 to disable warm-up)"
            )

        case_profile_latency = raw_case.get("profile_latency", profile_latency)
        if not isinstance(case_profile_latency, bool):
            raise ConfigError(
                f"{where}.profile_latency must be a boolean (true/false); "
                f"got {case_profile_latency!r}"
            )

        extra_args = _validate_extra_args(
            raw_case.get("extra_args", []), f"{where}.extra_args"
        )
        tags = _validate_tags(raw_case.get("tags", []), f"{where}.tags")
        case_env = _validate_env(raw_case.get("env", {}), f"{where}.env")
        case_metadata = _validate_metadata(
            raw_case.get("metadata", {}), f"{where}.metadata"
        )

        cases.append(
            {
                "name": name,
                "connect": case_connect,
                "codec": codec,
                "width": width,
                "height": height,
                "fps": fps,
                "audio": audio,
                "video_sink": video_sink,
                "video_decoder": video_decoder,
                "decoder": decoder,
                "audio_output": audio_output,
                "profile_latency": case_profile_latency,
                "repeats": case_repeats,
                "duration_seconds": case_duration,
                "warmup_runs": case_warmup_runs,
                "warmup_seconds": case_warmup_seconds,
                "extra_args": extra_args,
                "tags": tags,
                "env": case_env,
                "metadata": case_metadata,
            }
        )

    return {
        "host_cmd": host_cmd,
        "connect": connect_top,
        "out_dir": out_dir,
        "warmup_seconds": warmup_seconds,
        "warmup_runs": warmup_runs,
        "duration_seconds": duration_seconds,
        "repeats": repeats,
        "timeout_margin_seconds": margin,
        "metadata": metadata,
        "env": env,
        "phone_sampling": phone_sampling,
        "host_sampling": host_sampling,
        "profile_latency": profile_latency,
        "cases": cases,
    }


def load_config(path: Path) -> dict[str, Any]:
    try:
        text = _read_text(path)
    except OSError as exc:
        raise ConfigError(f"cannot read config {path}: {exc}") from exc
    try:
        raw = json.loads(
            text,
            parse_constant=lambda token: (_ for _ in ()).throw(
                ValueError(f"invalid JSON constant {token}")
            ),
        )
    except (json.JSONDecodeError, ValueError) as exc:
        raise ConfigError(f"invalid JSON in {path}: {exc}") from exc
    return validate_config(raw)


def select_cases(
    config: dict[str, Any],
    only: list[str] | None,
    tags: list[str] | None,
) -> dict[str, Any]:
    names = [case["name"] for case in config["cases"]]
    only_set = set(only or [])
    missing = sorted(name for name in only_set if name not in names)
    if missing:
        raise ConfigError(f"--only: unknown case(s): {', '.join(missing)}")
    tag_set = set(tags or [])

    selected = []
    for case in config["cases"]:
        if only_set and case["name"] not in only_set:
            continue
        if tag_set and not any(tag in tag_set for tag in case["tags"]):
            continue
        selected.append(case)

    result = copy.deepcopy(config)
    result["cases"] = selected
    return result


# ---------------------------------------------------------------------------
# Run plan and commands
# ---------------------------------------------------------------------------


def format_number(value: int | float) -> str:
    if isinstance(value, int):
        return str(value)
    if float(value).is_integer():
        return str(int(value))
    return f"{value:g}"


def merged_env(config: dict[str, Any], case: dict[str, Any]) -> dict[str, str]:
    env = os.environ.copy()
    env.update(config.get("env", {}))
    env.update(case.get("env", {}))
    return env


def make_schedule(case: dict[str, Any]) -> list[dict[str, Any]]:
    runs: list[dict[str, Any]] = []
    order = 1
    for index in range(1, case["warmup_runs"] + 1):
        runs.append(
            {
                "run_label": f"warmup-{index:02d}",
                "run_index": 0,
                "run_order": order,
                "warmup": True,
                "warmup_index": index,
                "seconds": case["warmup_seconds"],
            }
        )
        order += 1
    for index in range(1, case["repeats"] + 1):
        runs.append(
            {
                "run_label": f"run-{index:02d}",
                "run_index": index,
                "run_order": order,
                "warmup": False,
                "warmup_index": 0,
                "seconds": case["duration_seconds"],
            }
        )
        order += 1
    return runs


def build_host_command(
    config: dict[str, Any],
    case: dict[str, Any],
    seconds: int,
    run_dir: Path,
) -> list[str]:
    cmd = list(config["host_cmd"])
    cmd.extend(
        [
            "--connect",
            case["connect"],
            "--width",
            str(case["width"]),
            "--height",
            str(case["height"]),
            "--fps",
            format_number(case["fps"]),
            "--codec",
            str(case["codec"]),
            "--audio",
            str(case["audio"]),
            "--seconds",
            str(seconds),
            "--video-sink",
            case["video_sink"],
            "--decoder",
            case["decoder"],
            "--video-decoder",
            case["video_decoder"],
            "--audio-output",
            case["audio_output"],
            "--dump",
            str(run_dir),
        ]
    )
    if case.get("profile_latency", False):
        cmd.append("--profile-latency")
    cmd.extend(case["extra_args"])
    return cmd


def format_command(cmd: list[str]) -> str:
    if os.name == "nt":
        return subprocess.list2cmdline(cmd)
    return shlex.join(cmd)


def case_factors_text(case: dict[str, Any]) -> str:
    profile_latency = "true" if case.get("profile_latency", False) else "false"
    return (
        f"codec={case['codec']} {case['width']}x{case['height']}@{format_number(case['fps'])} "
        f"audio={case['audio']} video_sink={case['video_sink']} "
        f"decoder={case['decoder']} video_decoder={case['video_decoder']} "
        f"audio_output={case['audio_output']} profile_latency={profile_latency}"
    )


def total_plan_counts(config: dict[str, Any]) -> tuple[int, int, int]:
    warmups = sum(case["warmup_runs"] for case in config["cases"])
    measured = sum(case["repeats"] for case in config["cases"])
    return warmups + measured, warmups, measured


def _unique_session_dir(out_root: Path, stamp: str) -> Path:
    candidate = out_root / stamp
    if not candidate.exists():
        return candidate
    for index in range(1, 1000):
        alternative = out_root / f"{stamp}-{index:02d}"
        if not alternative.exists():
            return alternative
    return out_root / f"{stamp}-{os.getpid()}"


# ---------------------------------------------------------------------------
# Sanitization
# ---------------------------------------------------------------------------

PASSCODE_ARG_RE = re.compile(
    r"""(?i)(--passcode)(?:\s+|=)(?:"(?:[^"\\]|\\.)*"|'[^']*'|[^\s]+)"""
)
PASSCODE_KV_RE = re.compile(
    r"""(?i)\bpasscode\s*=\s*(?:"(?:[^"\\]|\\.)*"|'[^']*'|[^\s,;]+)"""
)
PEER_NAME_INLINE_RE = re.compile(
    r"""(?i)\bpeer_name\s*=\s*(?:"(?:[^"\\]|\\.)*"|'[^']*'|[^\s]+)"""
)
UID_INLINE_RE = re.compile(r"""(?i)\b(?:peer_)?uid\s*=\s*[0-9A-Fa-f]{32}\b""")


def sanitize_text(
    text: str,
    include_peer: bool = False,
    forbidden_values: list[str] | None = None,
    sensitive_values: list[str] | None = None,
) -> str:
    """Redact passcode/UID-like values, sensitive tokens, and peer names."""
    if not text:
        return text
    sanitized = PASSCODE_ARG_RE.sub(r"\1 [REDACTED]", text)
    sanitized = PASSCODE_KV_RE.sub("passcode=[REDACTED]", sanitized)
    sanitized = UID_INLINE_RE.sub(
        lambda match: f"{match.group(0).split('=', 1)[0]}=[REDACTED]", sanitized
    )
    for value in sensitive_values or []:
        if value:
            sanitized = sanitized.replace(value, "[REDACTED]")
    if not include_peer:
        kept_lines = []
        for line in sanitized.splitlines(keepends=True):
            if line.lstrip().lower().startswith("peer_name="):
                continue
            kept_lines.append(line)
        sanitized = "".join(kept_lines)
        sanitized = PEER_NAME_INLINE_RE.sub("peer_name=[REDACTED]", sanitized)
        for value in forbidden_values or []:
            if value:
                sanitized = sanitized.replace(value, "[REDACTED]")
    return sanitized


# ---------------------------------------------------------------------------
# Phone battery/temperature sampling (optional ADB dumpsys battery)
# ---------------------------------------------------------------------------


def _parse_battery_int(value: str) -> int | None:
    try:
        return int(value.strip().rstrip("%"))
    except ValueError:
        return None


def _parse_battery_bool(value: str) -> bool | None:
    lowered = value.strip().lower()
    if lowered == "true":
        return True
    if lowered == "false":
        return False
    return None


def parse_dumpsys_battery(text: str) -> dict[str, Any]:
    """Parse ``adb shell dumpsys battery`` output into sample fields."""
    result: dict[str, Any] = {
        "level_pct": None,
        "temperature_c": None,
        "status": None,
        "ac_powered": None,
        "usb_powered": None,
        "wireless_powered": None,
        "present": None,
        "voltage_mv": None,
    }
    if not text:
        return result
    for raw_line in text.replace("\r\n", "\n").replace("\r", "\n").split("\n"):
        line = raw_line.strip()
        if ":" not in line:
            continue
        key, value = line.split(":", 1)
        key = key.strip().lower()
        value = value.strip()
        if key == "level":
            result["level_pct"] = _parse_battery_int(value)
        elif key == "temperature":
            raw_temperature = _parse_battery_int(value)
            result["temperature_c"] = (
                round(raw_temperature / 10.0, 1)
                if raw_temperature is not None
                else None
            )
        elif key == "status":
            result["status"] = _parse_battery_int(value)
        elif key == "ac powered":
            result["ac_powered"] = _parse_battery_bool(value)
        elif key == "usb powered":
            result["usb_powered"] = _parse_battery_bool(value)
        elif key == "wireless powered":
            result["wireless_powered"] = _parse_battery_bool(value)
        elif key == "present":
            result["present"] = _parse_battery_bool(value)
        elif key == "voltage":
            result["voltage_mv"] = _parse_battery_int(value)
    return result


def resolve_adb_serial(env_name: str) -> str | None:
    """Read an optional ADB serial from the named environment variable.

    The value is intentionally never stored in config, metadata, or artifacts.
    """
    raw = os.environ.get(env_name)
    if raw is None:
        return None
    stripped = raw.strip()
    return stripped or None


def build_adb_command(adb_cmd: list[str], serial: str | None) -> list[str]:
    cmd = list(adb_cmd)
    if serial:
        cmd.extend(["-s", serial])
    cmd.extend(["shell", "dumpsys battery"])
    return cmd


class PhoneSampler:
    """Background ADB battery sampler for one host run."""

    def __init__(
        self,
        adb_cmd: list[str],
        serial: str | None,
        interval_seconds: float,
        timeout_seconds: float = ADB_SAMPLE_TIMEOUT_SECONDS,
    ) -> None:
        self._cmd = build_adb_command(adb_cmd, serial)
        self._interval = float(interval_seconds)
        self._timeout = float(timeout_seconds)
        self._sensitive_values = [serial] if serial else []
        self._samples: list[dict[str, Any]] = []
        self._lock = threading.Lock()
        self._stop_event = threading.Event()
        self._thread: threading.Thread | None = None
        self._t0: float | None = None
        self._active_proc: subprocess.Popen[Any] | None = None
        self._discard_inflight = False

    def _sanitize_error(self, text: str) -> str:
        return sanitize_text(
            text,
            include_peer=True,
            sensitive_values=self._sensitive_values,
        )

    @staticmethod
    def _kill_process(proc: subprocess.Popen[Any]) -> None:
        try:
            proc.kill()
        except OSError:
            pass

    def _run_adb(
        self, elapsed_seconds: float, abort_on_stop: bool = False
    ) -> dict[str, Any] | None:
        timestamp = utc_now_iso()
        sample: dict[str, Any] = {
            "timestamp_utc": timestamp,
            "elapsed_seconds": round(max(float(elapsed_seconds), 0.0), 4),
            "level_pct": None,
            "temperature_c": None,
            "status": None,
            "ac_powered": None,
            "usb_powered": None,
            "wireless_powered": None,
            "present": None,
            "voltage_mv": None,
            "error": None,
        }
        with self._lock:
            self._discard_inflight = False
        if abort_on_stop and self._stop_event.is_set():
            return None
        try:
            proc = subprocess.Popen(
                self._cmd,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
        except (OSError, ValueError) as exc:
            sample["error"] = self._sanitize_error(f"failed to start adb command: {exc}")
            return sample

        discard_now = False
        with self._lock:
            self._active_proc = proc
            discard_now = abort_on_stop and (
                self._discard_inflight or self._stop_event.is_set()
            )
        if discard_now:
            self._kill_process(proc)
            try:
                proc.communicate(timeout=1.0)
            except (subprocess.TimeoutExpired, OSError, ValueError):
                pass
            with self._lock:
                if self._active_proc is proc:
                    self._active_proc = None
                self._discard_inflight = False
            return None
        discard = False
        try:
            try:
                stdout, stderr = proc.communicate(timeout=self._timeout)
            except subprocess.TimeoutExpired:
                self._kill_process(proc)
                try:
                    proc.communicate(timeout=1.0)
                except (subprocess.TimeoutExpired, OSError, ValueError):
                    pass
                sample["error"] = self._sanitize_error(
                    f"adb timed out after {self._timeout:g}s"
                )
                return sample
            except (OSError, ValueError) as exc:
                sample["error"] = self._sanitize_error(f"adb sampling failed: {exc}")
                return sample
        finally:
            with self._lock:
                if self._active_proc is proc:
                    self._active_proc = None
                discard = self._discard_inflight
                self._discard_inflight = False

        if discard:
            return None
        if proc.returncode != 0:
            detail = " ".join((stderr or stdout or "").split())
            message = f"adb exited with code {proc.returncode}"
            if detail:
                message = f"{message}: {detail}"
            sample["error"] = self._sanitize_error(message)
            return sample

        parsed = parse_dumpsys_battery(stdout)
        sample.update(parsed)
        if not any(parsed[key] is not None for key in parsed):
            sample["error"] = "adb returned no parseable dumpsys battery fields"
        return sample

    def _record(self, sample: dict[str, Any]) -> None:
        with self._lock:
            self._samples.append(sample)

    def sample_at(self, elapsed_seconds: float) -> None:
        sample = self._run_adb(elapsed_seconds)
        if sample is not None:
            self._record(sample)

    def start(self, t0: float) -> None:
        self._t0 = t0
        thread = threading.Thread(
            target=self._loop,
            name="phone-sampler",
            daemon=True,
        )
        self._thread = thread
        thread.start()

    def _loop(self) -> None:
        t0 = self._t0
        if t0 is None:
            return
        while not self._stop_event.wait(self._interval):
            sample = self._run_adb(
                time.monotonic() - t0, abort_on_stop=True
            )
            if sample is not None:
                self._record(sample)
            if self._stop_event.is_set():
                break

    def stop_and_join(self, join_timeout: float = 1.0) -> None:
        """Stop the polling thread promptly, terminating a slow in-flight ADB call."""
        self._stop_event.set()
        thread = self._thread
        if thread is None:
            return
        thread.join(timeout=join_timeout)
        if thread.is_alive():
            with self._lock:
                self._discard_inflight = True
                proc = self._active_proc
            if proc is not None:
                self._kill_process(proc)
            thread.join(timeout=2.0)
        if not thread.is_alive():
            self._thread = None

    def samples(self) -> list[dict[str, Any]]:
        with self._lock:
            return list(self._samples)


# ---------------------------------------------------------------------------
# Host process CPU/RSS sampling (optional, best-effort process tree)
# ---------------------------------------------------------------------------


class HostProcessNotFoundError(RuntimeError):
    """Raised when the sampled host process (or its tree) is gone."""


def _collect_process_tree(entries: dict[int, int], root_pid: int) -> set[int]:
    """Return ``root_pid`` plus all descendants from a pid -> parent-pid map."""
    if root_pid not in entries:
        return set()
    children: dict[int, list[int]] = {}
    for pid, parent_pid in entries.items():
        children.setdefault(parent_pid, []).append(pid)
    tree = {root_pid}
    stack = [root_pid]
    while stack:
        parent = stack.pop()
        for child in children.get(parent, []):
            if child not in tree:
                tree.add(child)
                stack.append(child)
    return tree


class _WinFileTime(ctypes.Structure):
    _fields_ = [
        ("dwLowDateTime", ctypes.c_uint32),
        ("dwHighDateTime", ctypes.c_uint32),
    ]


class _WinProcessEntry32W(ctypes.Structure):
    _fields_ = [
        ("dwSize", ctypes.c_uint32),
        ("cntUsage", ctypes.c_uint32),
        ("th32ProcessID", ctypes.c_uint32),
        ("th32DefaultHeapID", ctypes.c_size_t),
        ("th32ModuleID", ctypes.c_uint32),
        ("cntThreads", ctypes.c_uint32),
        ("th32ParentProcessID", ctypes.c_uint32),
        ("pcPriClassBase", ctypes.c_int32),
        ("dwFlags", ctypes.c_uint32),
        ("szExeFile", ctypes.c_wchar * 260),
    ]


class _WinProcessMemoryCounters(ctypes.Structure):
    _fields_ = [
        ("cb", ctypes.c_uint32),
        ("PageFaultCount", ctypes.c_uint32),
        ("PeakWorkingSetSize", ctypes.c_size_t),
        ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
        ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t),
        ("PeakPagefileUsage", ctypes.c_size_t),
    ]


class _WindowsProcessBackend:
    """ctypes kernel32/psapi sampler for Windows process trees."""

    PROCESS_QUERY_INFORMATION = 0x0400
    PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
    PROCESS_VM_READ = 0x0010
    TH32CS_SNAPPROCESS = 0x00000002
    ERROR_INVALID_PARAMETER = 87

    def __init__(self) -> None:
        if os.name != "nt":
            raise OSError(
                "Windows process sampling backend is only available on Windows"
            )
        self._kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        self._psapi = ctypes.WinDLL("psapi", use_last_error=True)
        self._invalid_handle = ctypes.c_void_p(-1).value
        self._configure_functions()

    def _configure_functions(self) -> None:
        kernel32 = self._kernel32
        kernel32.OpenProcess.argtypes = [
            ctypes.c_uint32,
            ctypes.c_int,
            ctypes.c_uint32,
        ]
        kernel32.OpenProcess.restype = ctypes.c_void_p
        kernel32.CloseHandle.argtypes = [ctypes.c_void_p]
        kernel32.CloseHandle.restype = ctypes.c_int
        kernel32.GetProcessTimes.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(_WinFileTime),
            ctypes.POINTER(_WinFileTime),
            ctypes.POINTER(_WinFileTime),
            ctypes.POINTER(_WinFileTime),
        ]
        kernel32.GetProcessTimes.restype = ctypes.c_int
        kernel32.CreateToolhelp32Snapshot.argtypes = [
            ctypes.c_uint32,
            ctypes.c_uint32,
        ]
        kernel32.CreateToolhelp32Snapshot.restype = ctypes.c_void_p
        kernel32.Process32FirstW.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(_WinProcessEntry32W),
        ]
        kernel32.Process32FirstW.restype = ctypes.c_int
        kernel32.Process32NextW.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(_WinProcessEntry32W),
        ]
        kernel32.Process32NextW.restype = ctypes.c_int
        self._psapi.GetProcessMemoryInfo.argtypes = [
            ctypes.c_void_p,
            ctypes.POINTER(_WinProcessMemoryCounters),
            ctypes.c_uint32,
        ]
        self._psapi.GetProcessMemoryInfo.restype = ctypes.c_int

    @staticmethod
    def _error_text(code: int) -> str:
        if not code:
            return "unknown error"
        try:
            text = ctypes.FormatError(code).strip()
        except Exception:
            text = ""
        return f"{text} (error {code})" if text else f"error {code}"

    @staticmethod
    def _filetime_seconds(value: _WinFileTime) -> float:
        ticks = (int(value.dwHighDateTime) << 32) | int(value.dwLowDateTime)
        return ticks / 10_000_000.0

    def _snapshot(self) -> dict[int, int]:
        snapshot = self._kernel32.CreateToolhelp32Snapshot(
            self.TH32CS_SNAPPROCESS, 0
        )
        if not snapshot or snapshot == self._invalid_handle:
            code = ctypes.get_last_error()
            raise OSError(
                f"CreateToolhelp32Snapshot failed: {self._error_text(code)}"
            )
        entries: dict[int, int] = {}
        try:
            entry = _WinProcessEntry32W()
            entry.dwSize = ctypes.sizeof(_WinProcessEntry32W)
            ok = self._kernel32.Process32FirstW(snapshot, ctypes.byref(entry))
            while ok:
                entries[int(entry.th32ProcessID)] = int(
                    entry.th32ParentProcessID
                )
                ok = self._kernel32.Process32NextW(
                    snapshot, ctypes.byref(entry)
                )
        finally:
            self._kernel32.CloseHandle(snapshot)
        return entries

    def _open_process(self, pid: int) -> tuple[int | None, int]:
        last_error = 0
        for access in (
            self.PROCESS_QUERY_LIMITED_INFORMATION | self.PROCESS_VM_READ,
            self.PROCESS_QUERY_INFORMATION | self.PROCESS_VM_READ,
        ):
            handle = self._kernel32.OpenProcess(access, 0, pid)
            if handle:
                return int(handle), 0
            last_error = ctypes.get_last_error()
        return None, last_error

    def _query_process(self, pid: int) -> tuple[float, int]:
        handle, error_code = self._open_process(pid)
        if not handle:
            if error_code == self.ERROR_INVALID_PARAMETER:
                raise HostProcessNotFoundError(
                    f"host process {pid} is no longer running"
                )
            raise OSError(
                f"OpenProcess failed for process {pid}: "
                f"{self._error_text(error_code)}"
            )
        try:
            creation = _WinFileTime()
            exit_time = _WinFileTime()
            kernel = _WinFileTime()
            user = _WinFileTime()
            if not self._kernel32.GetProcessTimes(
                handle,
                ctypes.byref(creation),
                ctypes.byref(exit_time),
                ctypes.byref(kernel),
                ctypes.byref(user),
            ):
                code = ctypes.get_last_error()
                raise OSError(
                    f"GetProcessTimes failed for process {pid}: "
                    f"{self._error_text(code)}"
                )
            cpu_seconds = self._filetime_seconds(
                kernel
            ) + self._filetime_seconds(user)
            counters = _WinProcessMemoryCounters()
            counters.cb = ctypes.sizeof(_WinProcessMemoryCounters)
            if not self._psapi.GetProcessMemoryInfo(
                handle, ctypes.byref(counters), counters.cb
            ):
                code = ctypes.get_last_error()
                raise OSError(
                    f"GetProcessMemoryInfo failed for process {pid}: "
                    f"{self._error_text(code)}"
                )
            return cpu_seconds, int(counters.WorkingSetSize)
        finally:
            self._kernel32.CloseHandle(handle)

    def sample(self, root_pid: int) -> tuple[float, int, int]:
        entries = self._snapshot()
        tree = _collect_process_tree(entries, root_pid)
        if not tree:
            raise HostProcessNotFoundError(
                f"host process {root_pid} not found in process snapshot"
            )
        total_cpu = 0.0
        total_rss = 0
        process_count = 0
        for pid in sorted(tree):
            try:
                cpu_seconds, rss_bytes = self._query_process(pid)
            except (HostProcessNotFoundError, OSError):
                if pid == root_pid:
                    raise
                continue
            total_cpu += cpu_seconds
            total_rss += rss_bytes
            process_count += 1
        if process_count == 0:
            raise HostProcessNotFoundError(
                f"host process {root_pid} could not be sampled"
            )
        return total_cpu, total_rss, process_count


class _PosixProcessBackend:
    """Linux/POSIX /proc sampler for process trees."""

    def __init__(self) -> None:
        try:
            ticks_per_second = os.sysconf("SC_CLK_TCK")
            page_size = os.sysconf("SC_PAGE_SIZE")
        except (AttributeError, OSError, ValueError) as exc:
            raise OSError(f"/proc process sampling unavailable: {exc}") from exc
        if (
            not isinstance(ticks_per_second, (int, float))
            or ticks_per_second <= 0
        ):
            raise OSError(
                "/proc process sampling unavailable: invalid SC_CLK_TCK"
            )
        if not isinstance(page_size, (int, float)) or page_size <= 0:
            raise OSError(
                "/proc process sampling unavailable: invalid SC_PAGE_SIZE"
            )
        self._ticks_per_second = float(ticks_per_second)
        self._page_size = int(page_size)

    @staticmethod
    def parse_stat(text: str) -> tuple[int, int, int]:
        """Parse ``/proc/<pid>/stat`` into (ppid, utime_ticks, stime_ticks)."""
        open_paren = text.find("(")
        close_paren = text.rfind(")")
        if open_paren < 0 or close_paren <= open_paren:
            raise ValueError("malformed /proc/<pid>/stat")
        fields = text[close_paren + 1 :].split()
        if len(fields) < 13:
            raise ValueError("truncated /proc/<pid>/stat")
        return int(fields[1]), int(fields[11]), int(fields[12])

    @classmethod
    def _read_stat(cls, pid: int) -> tuple[int, int, int]:
        with open(
            f"/proc/{pid}/stat", "r", encoding="utf-8", errors="replace"
        ) as handle:
            return cls.parse_stat(handle.read())

    def _snapshot(self) -> tuple[dict[int, int], dict[int, int]]:
        try:
            with os.scandir("/proc") as iterator:
                names = [entry.name for entry in iterator]
        except OSError as exc:
            raise OSError(f"cannot list /proc: {exc}") from exc
        parents: dict[int, int] = {}
        cpu_ticks: dict[int, int] = {}
        for name in names:
            if not name.isdigit():
                continue
            pid = int(name)
            try:
                ppid, utime, stime = self._read_stat(pid)
            except (OSError, ValueError):
                continue
            parents[pid] = ppid
            cpu_ticks[pid] = utime + stime
        return parents, cpu_ticks

    def sample(self, root_pid: int) -> tuple[float, int, int]:
        parents, cpu_ticks = self._snapshot()
        tree = _collect_process_tree(parents, root_pid)
        if not tree:
            raise HostProcessNotFoundError(
                f"host process {root_pid} not found in /proc"
            )
        total_ticks = 0
        total_rss_bytes = 0
        process_count = 0
        for pid in sorted(tree):
            try:
                with open(
                    f"/proc/{pid}/statm",
                    "r",
                    encoding="utf-8",
                    errors="replace",
                ) as handle:
                    statm = handle.read().split()
                rss_pages = int(statm[1])
            except (OSError, ValueError, IndexError) as exc:
                if pid == root_pid:
                    raise HostProcessNotFoundError(
                        f"host process {root_pid} statm unreadable: {exc}"
                    ) from exc
                continue
            total_ticks += cpu_ticks.get(pid, 0)
            total_rss_bytes += rss_pages * self._page_size
            process_count += 1
        if process_count == 0:
            raise HostProcessNotFoundError(
                f"host process {root_pid} could not be sampled"
            )
        return (
            float(total_ticks) / self._ticks_per_second,
            total_rss_bytes,
            process_count,
        )


def create_host_backend() -> Any:
    """Create the platform host-sampling backend or raise OSError."""
    if os.name == "nt":
        return _WindowsProcessBackend()
    if os.path.isdir("/proc"):
        return _PosixProcessBackend()
    raise OSError(
        "host process sampling unavailable on this platform "
        "(requires Windows process APIs or /proc)"
    )


def detect_host_wrapper_warning(cmd: list[str]) -> str | None:
    """Warn when the configured host command runs through cargo."""
    if not cmd:
        return None
    executable = str(cmd[0]).replace("\\", "/").rsplit("/", 1)[-1].lower()
    if executable in ("cargo", "cargo.exe"):
        return CARGO_WRAPPER_WARNING
    return None


class HostSampler:
    """Background process-tree CPU/RSS sampler for one host run."""

    def __init__(
        self,
        pid: int,
        interval_seconds: float = DEFAULT_HOST_INTERVAL_SECONDS,
    ) -> None:
        self._pid = int(pid)
        self._interval = float(interval_seconds)
        self._samples: list[dict[str, Any]] = []
        self._lock = threading.Lock()
        self._stop_event = threading.Event()
        self._thread: threading.Thread | None = None
        self._t0: float | None = None
        self._backend: Any = None
        self._backend_error: str | None = None
        self._prev_cpu: tuple[float, float] | None = None
        self._recorded_ok = False
        self._root_gone = False

    def _sanitize_error(self, text: str) -> str:
        return sanitize_text(text, include_peer=True)

    def _get_backend(self) -> Any:
        if self._backend is not None:
            return self._backend
        if self._backend_error is not None:
            raise OSError(self._backend_error)
        try:
            self._backend = create_host_backend()
        except Exception as exc:
            self._backend_error = str(exc)
            raise
        return self._backend

    def _take_sample(
        self, elapsed_seconds: float
    ) -> dict[str, Any] | None:
        elapsed = max(float(elapsed_seconds), 0.0)
        sample: dict[str, Any] = {
            "timestamp_utc": utc_now_iso(),
            "elapsed_seconds": round(elapsed, 4),
            "cpu_pct": None,
            "rss_mb": None,
            "process_count": None,
            "error": None,
        }
        try:
            backend = self._get_backend()
            cpu_time_s, rss_bytes, process_count = backend.sample(self._pid)
        except HostProcessNotFoundError as exc:
            if self._recorded_ok:
                # The run ended between the last tick and stop(); ignore the
                # post-exit miss instead of emitting a spurious error row.
                self._root_gone = True
                return None
            sample["error"] = self._sanitize_error(
                f"host process sampling failed: {exc}"
            )
            return sample
        except Exception as exc:
            # Optional sampling must never abort a run or kill its thread.
            sample["error"] = self._sanitize_error(
                f"host process sampling failed: {exc}"
            )
            return sample

        rss_mb = float(rss_bytes) / (1024.0 * 1024.0)
        cpu_pct: float | None = None
        if self._prev_cpu is not None:
            previous_elapsed, previous_cpu = self._prev_cpu
            wall_delta = elapsed - previous_elapsed
            if wall_delta > 0:
                cpu_delta = max(float(cpu_time_s) - previous_cpu, 0.0)
                cpu_pct = round(cpu_delta / wall_delta * 100.0, 4)
        self._prev_cpu = (elapsed, float(cpu_time_s))
        self._recorded_ok = True
        sample.update(
            {
                "cpu_pct": cpu_pct,
                "rss_mb": round(rss_mb, 4),
                "process_count": int(process_count),
                "cpu_time_s": float(cpu_time_s),
            }
        )
        return sample

    def _record(self, sample: dict[str, Any]) -> None:
        with self._lock:
            self._samples.append(sample)

    def _sample_from_clock(self) -> None:
        t0 = self._t0
        if t0 is None:
            return
        sample = self._take_sample(time.monotonic() - t0)
        if sample is not None:
            self._record(sample)

    def sample_at(self, elapsed_seconds: float) -> None:
        sample = self._take_sample(elapsed_seconds)
        if sample is not None:
            self._record(sample)

    def start(self, t0: float) -> None:
        self._t0 = float(t0)
        self._sample_from_clock()
        thread = threading.Thread(
            target=self._loop,
            name="host-sampler",
            daemon=True,
        )
        self._thread = thread
        thread.start()

    def _loop(self) -> None:
        while not self._stop_event.wait(self._interval):
            if self._root_gone:
                break
            self._sample_from_clock()
            if self._root_gone or self._stop_event.is_set():
                break

    def stop_and_join(self, join_timeout: float = 1.0) -> None:
        self._stop_event.set()
        thread = self._thread
        if thread is None:
            return
        thread.join(timeout=join_timeout)
        if thread.is_alive():
            thread.join(timeout=1.0)
        if not thread.is_alive():
            self._thread = None

    def samples(self) -> list[dict[str, Any]]:
        with self._lock:
            return list(self._samples)


# ---------------------------------------------------------------------------
# Host summary parsing and derived metrics
# ---------------------------------------------------------------------------

LINE_KEYS = (
    "stop_reason",
    "selected_format",
    "peer_name",
    "phone_battery_last",
    "tx_error",
    "worker_errors",
)

KV_RE = re.compile(r'([A-Za-z_][A-Za-z0-9_]*)=(?:"((?:[^"\\]|\\.)*)"|([^\s)]+))')


def _unescape_quoted(value: str) -> str:
    return re.sub(
        r"\\(.)",
        lambda match: {
            "n": "\n",
            "t": "\t",
            "r": "\r",
            "\\": "\\",
            '"': '"',
            "'": "'",
        }.get(match.group(1), match.group(1)),
        value,
    )


def _unquote_scalar(value: str) -> str:
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
        return _unescape_quoted(value[1:-1])
    return value


def _parse_kv_pairs(text: str) -> dict[str, str]:
    pairs: dict[str, str] = {}
    for match in KV_RE.finditer(text):
        key = match.group(1)
        if match.group(2) is not None:
            pairs[key] = _unescape_quoted(match.group(2))
        else:
            pairs[key] = match.group(3)
    return pairs


def _int_or_raw(value: str | None) -> int | str | None:
    if value is None:
        return None
    try:
        return int(value)
    except ValueError:
        return value


def _float_or_raw(value: str | None) -> float | str | None:
    """Parse a finite float token, preserving malformed tokens verbatim."""
    if value is None:
        return None
    try:
        parsed = float(value)
    except ValueError:
        return value
    return parsed if math.isfinite(parsed) else value


def _set_if_present(out: dict[str, Any], key: str, pairs: dict[str, str], pair_key: str) -> None:
    if pair_key in pairs:
        out[key] = _int_or_raw(pairs[pair_key])


def parse_summary(text: str) -> dict[str, Any]:
    """Parse the host's key=value summary text into canonical row fields."""
    out: dict[str, Any] = {}
    if not text:
        return out
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line == "--- session summary ---":
            continue

        if line.startswith("rx_frames="):
            pairs = _parse_kv_pairs(line)
            _set_if_present(out, "rx_frames", pairs, "rx_frames")
            _set_if_present(out, "rx_bytes", pairs, "rx_bytes")
            continue

        handled = False
        for key in LINE_KEYS:
            if line.startswith(key + "="):
                value = line[len(key) + 1 :].strip()
                if key == "phone_battery_last":
                    stripped = value.rstrip("%").strip()
                    out[key] = _int_or_raw(stripped)
                elif key == "peer_name":
                    out[key] = _unquote_scalar(value)
                else:
                    out[key] = value
                handled = True
                break
        if handled:
            continue

        if line.startswith("rx:"):
            pairs = _parse_kv_pairs(line[len("rx:") :])
            _set_if_present(out, "video_rx", pairs, "video")
            _set_if_present(out, "video_config_rx", pairs, "config")
            _set_if_present(out, "audio_rx", pairs, "audio")
            _set_if_present(out, "control_rx", pairs, "control")
            _set_if_present(out, "unknown_rx", pairs, "unknown")
        elif line.startswith("tx:"):
            pairs = _parse_kv_pairs(line[len("tx:") :])
            _set_if_present(out, "tx_sent_frames", pairs, "frames")
            _set_if_present(out, "tx_sent_bytes", pairs, "bytes")
            _set_if_present(out, "acks_sent", pairs, "acks")
            _set_if_present(out, "challenge_replies", pairs, "challenge_replies")
        elif line.startswith("video:"):
            pairs = _parse_kv_pairs(line[len("video:") :])
            _set_if_present(out, "video_processed", pairs, "processed")
            _set_if_present(out, "video_decoded", pairs, "decoded")
            _set_if_present(out, "video_skipped", pairs, "skipped")
            _set_if_present(out, "video_dropped_acks", pairs, "dropped_acks")
            _set_if_present(out, "video_epoch_resets", pairs, "epochs")
            _set_if_present(out, "video_decode_errors", pairs, "decode_errors")
        elif line.startswith("queue:"):
            pairs = _parse_kv_pairs(line[len("queue:") :])
            _set_if_present(out, "queue_max_bytes", pairs, "max_bytes")
            _set_if_present(out, "queue_dropped_frames", pairs, "dropped_frames")
            _set_if_present(out, "queue_overflow_events", pairs, "overflow_events")
        elif line.startswith("video_sink:"):
            pairs = _parse_kv_pairs(line[len("video_sink:") :])
            if "name" in pairs:
                out["video_sink_name"] = pairs["name"]
            _set_if_present(out, "video_published", pairs, "published")
            _set_if_present(out, "video_dropped_sink", pairs, "dropped")
            _set_if_present(out, "video_publish_errors", pairs, "publish_errors")
            _set_if_present(out, "video_sink_resizes", pairs, "resizes")
        elif line.startswith("audio:"):
            pairs = _parse_kv_pairs(line[len("audio:") :])
            _set_if_present(out, "audio_processed", pairs, "processed")
            _set_if_present(out, "audio_decoded", pairs, "decoded")
            _set_if_present(out, "audio_samples", pairs, "samples")
            _set_if_present(out, "audio_bytes", pairs, "bytes")
            _set_if_present(out, "audio_dropped", pairs, "dropped")
            _set_if_present(out, "audio_decode_errors", pairs, "decode_errors")
        elif line.startswith("audio_output:"):
            remainder = line[len("audio_output:") :].strip()
            stream_error_value: str | None = None
            if "stream_error=" in remainder:
                remainder, tail = remainder.split("stream_error=", 1)
                tail = tail.strip()
                stream_error_value = _unquote_scalar(tail) if tail else ""
            pairs = _parse_kv_pairs(remainder)
            if "device" in pairs:
                out["audio_output_device"] = pairs["device"]
            if "format" in pairs:
                out["audio_output_format"] = pairs["format"]
            for pair_key, key in (
                ("rate", "audio_output_rate"),
                ("channels", "audio_output_channels"),
                ("frames", "audio_output_frames"),
                ("audio_frames", "audio_output_audio_frames"),
                ("prefill_frames", "audio_output_prefill_frames"),
                ("underruns", "audio_output_underruns"),
                ("trimmed_samples", "audio_output_trimmed_samples"),
                ("trims", "audio_output_trims"),
                ("queue_pushed", "audio_output_queue_pushed"),
                ("queue_dropped", "audio_output_queue_dropped"),
                ("stream_errors", "audio_output_stream_errors"),
            ):
                _set_if_present(out, key, pairs, pair_key)
            if stream_error_value is not None and stream_error_value != "":
                out["audio_output_stream_error"] = stream_error_value
        elif line.startswith("latency:"):
            pairs = _parse_kv_pairs(line[len("latency:") :])
            _set_if_present(out, "latency_enabled", pairs, "enabled")
            _set_if_present(out, "latency_frames", pairs, "frames")
            _set_if_present(out, "latency_epochs", pairs, "epochs")
        elif line.startswith("latency_startup:"):
            pairs = _parse_kv_pairs(line[len("latency_startup:") :])
            for suffix in LATENCY_STARTUP_KEYS:
                if suffix in pairs:
                    out[f"latency_{suffix}"] = _float_or_raw(pairs[suffix])
        elif line.startswith("latency_"):
            for stage in LATENCY_STAGES:
                prefix = f"latency_{stage}:"
                if not line.startswith(prefix):
                    continue
                pairs = _parse_kv_pairs(line[len(prefix) :])
                if "n" in pairs:
                    out[f"latency_{stage}_n"] = _int_or_raw(pairs["n"])
                for suffix in LATENCY_STAGE_METRIC_SUFFIXES:
                    if suffix == "n":
                        continue
                    pair_key = f"{suffix}_ms"
                    if pair_key in pairs:
                        out[f"latency_{stage}_{suffix}"] = _float_or_raw(
                            pairs[pair_key]
                        )
                break
    return out


def has_summary_fields(parsed: dict[str, Any]) -> bool:
    return any(
        key in parsed
        for key in ("stop_reason", "rx_frames", "rx_bytes", "video_processed", "selected_format")
    )


def extract_summary_from_stdout(stdout_text: str) -> str | None:
    marker = "--- session summary ---"
    lines = stdout_text.splitlines()
    for index in range(len(lines) - 1, -1, -1):
        if lines[index].strip() == marker:
            return "\n".join(lines[index:]) + "\n"
    return None


def parse_selected_format(selected: str | None) -> dict[str, Any]:
    result: dict[str, Any] = {
        "selected_width": None,
        "selected_height": None,
        "selected_fps": None,
        "selected_codec": None,
        "selected_audio_enable": None,
    }
    if not isinstance(selected, str) or not selected:
        return result
    match = re.match(r"^\s*(\d+)x(\d+)@([0-9]+(?:\.[0-9]+)?)", selected)
    if match:
        result["selected_width"] = int(match.group(1))
        result["selected_height"] = int(match.group(2))
        fps_text = match.group(3)
        fps_value = float(fps_text)
        result["selected_fps"] = (
            int(fps_text) if "." not in fps_text and fps_value.is_integer() else fps_value
        )
    codec_match = re.search(r"\bcodec=(\d+)", selected)
    if codec_match:
        result["selected_codec"] = int(codec_match.group(1))
    audio_match = re.search(r"\baudio_enable=(\d+)", selected)
    if audio_match:
        result["selected_audio_enable"] = int(audio_match.group(1))
    return result


def _metric_number(fields: dict[str, Any], key: str) -> float | None:
    value = fields.get(key)
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    return float(value)


def _round4(value: float | None) -> float | None:
    return round(value, 4) if value is not None else None


def compute_metrics(fields: dict[str, Any], elapsed_seconds: float) -> dict[str, float | None]:
    """Derive rates and percentages from parsed host counter fields."""
    elapsed = float(elapsed_seconds) if elapsed_seconds is not None else 0.0
    positive_elapsed = elapsed if elapsed > 0 else None

    decoded = _metric_number(fields, "video_decoded")
    published = _metric_number(fields, "video_published")
    processed = _metric_number(fields, "video_processed")
    skipped = _metric_number(fields, "video_skipped")
    dropped_sink = _metric_number(fields, "video_dropped_sink")
    decode_errors = _metric_number(fields, "video_decode_errors")
    rx_bytes = _metric_number(fields, "rx_bytes")

    fps_decoded = (
        _round4(decoded / positive_elapsed)
        if decoded is not None and positive_elapsed
        else None
    )
    fps_published = (
        _round4(published / positive_elapsed)
        if published is not None and positive_elapsed
        else None
    )
    frame_drop_pct = (
        _round4(skipped / processed * 100.0)
        if skipped is not None and processed is not None and processed > 0
        else None
    )
    sink_drop_pct = (
        _round4(dropped_sink / decoded * 100.0)
        if dropped_sink is not None and decoded is not None and decoded > 0
        else None
    )
    decode_error_pct = (
        _round4(decode_errors / processed * 100.0)
        if decode_errors is not None and processed is not None and processed > 0
        else None
    )
    bitrate_kbps = (
        _round4(rx_bytes * 8.0 / positive_elapsed / 1000.0)
        if rx_bytes is not None and positive_elapsed
        else None
    )
    return {
        "fps_decoded": fps_decoded,
        "fps_published": fps_published,
        "frame_drop_pct": frame_drop_pct,
        "sink_drop_pct": sink_drop_pct,
        "decode_error_pct": decode_error_pct,
        "bitrate_kbps": bitrate_kbps,
    }


def compute_phone_metrics(
    samples: list[dict[str, Any]],
    elapsed_seconds: float,
) -> dict[str, Any]:
    """Derive per-run battery/temperature metrics from phone samples."""
    levels: list[int | float] = []
    temperatures: list[float] = []
    errors: list[str] = []
    for sample in samples:
        level = sample.get("level_pct")
        if isinstance(level, (int, float)) and not isinstance(level, bool):
            levels.append(level)
        temperature = sample.get("temperature_c")
        if isinstance(temperature, (int, float)) and not isinstance(temperature, bool):
            temperatures.append(float(temperature))
        error = sample.get("error")
        if isinstance(error, str) and error and error not in errors:
            errors.append(error)

    start_pct = levels[0] if levels else None
    end_pct = levels[-1] if levels else None
    delta_pct = (
        end_pct - start_pct
        if start_pct is not None and end_pct is not None
        else None
    )
    start_temp = temperatures[0] if temperatures else None
    end_temp = temperatures[-1] if temperatures else None
    temp_delta = (
        _round4(end_temp - start_temp)
        if start_temp is not None and end_temp is not None
        else None
    )
    temp_max = max(temperatures) if temperatures else None

    elapsed = float(elapsed_seconds) if elapsed_seconds is not None else 0.0
    trend = None
    if delta_pct is not None and elapsed >= 60.0:
        trend = _round4(float(delta_pct) / (elapsed / 60.0))

    return {
        "phone_battery_start_pct": start_pct,
        "phone_battery_end_pct": end_pct,
        "phone_battery_delta_pct": delta_pct,
        "phone_battery_trend_pct_per_min": trend,
        "phone_temp_start_c": start_temp,
        "phone_temp_end_c": end_temp,
        "phone_temp_delta_c": temp_delta,
        "phone_temp_max_c": temp_max,
        "phone_sample_count": len(samples),
        "phone_sampler_error": "; ".join(errors) if errors else None,
    }


def compute_host_metrics(
    samples: list[dict[str, Any]],
    warning: str | None = None,
) -> dict[str, Any]:
    """Derive per-run host CPU/RSS metrics from host sampler rows."""
    cpu_pct_values: list[float] = []
    rss_values: list[float] = []
    errors: list[str] = []
    cpu_samples: list[tuple[float, float]] = []
    for sample in samples:
        cpu_pct = sample.get("cpu_pct")
        if isinstance(cpu_pct, (int, float)) and not isinstance(cpu_pct, bool):
            cpu_pct_values.append(float(cpu_pct))
        rss_mb = sample.get("rss_mb")
        if isinstance(rss_mb, (int, float)) and not isinstance(rss_mb, bool):
            rss_values.append(float(rss_mb))
        cpu_time_s = sample.get("cpu_time_s")
        elapsed = sample.get("elapsed_seconds")
        if (
            isinstance(cpu_time_s, (int, float))
            and not isinstance(cpu_time_s, bool)
            and isinstance(elapsed, (int, float))
            and not isinstance(elapsed, bool)
        ):
            cpu_samples.append((float(elapsed), float(cpu_time_s)))
        error = sample.get("error")
        if isinstance(error, str) and error and error not in errors:
            errors.append(error)

    total_cpu_time: float | None = None
    if len(cpu_samples) >= 2:
        total = 0.0
        for index in range(1, len(cpu_samples)):
            previous_elapsed, previous_cpu = cpu_samples[index - 1]
            current_elapsed, current_cpu = cpu_samples[index]
            if current_elapsed <= previous_elapsed:
                continue
            total += max(current_cpu - previous_cpu, 0.0)
        total_cpu_time = _round4(total)

    return {
        "host_cpu_pct_mean": (
            _round4(statistics.mean(cpu_pct_values)) if cpu_pct_values else None
        ),
        "host_cpu_pct_max": (
            _round4(max(cpu_pct_values)) if cpu_pct_values else None
        ),
        "host_cpu_time_total_s": total_cpu_time,
        "host_rss_mb_mean": (
            _round4(statistics.mean(rss_values)) if rss_values else None
        ),
        "host_rss_mb_peak": (
            _round4(max(rss_values)) if rss_values else None
        ),
        "host_sample_count": len(samples),
        "host_sampler_warning": warning if warning else None,
        "host_sampler_error": "; ".join(errors) if errors else None,
    }


# ---------------------------------------------------------------------------
# Execution
# ---------------------------------------------------------------------------


def _terminate_process_tree(proc: subprocess.Popen[Any]) -> None:
    if os.name == "nt":
        try:
            subprocess.run(
                ["taskkill", "/F", "/T", "/PID", str(proc.pid)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=10,
                check=False,
            )
        except (OSError, subprocess.SubprocessError):
            pass
    else:
        try:
            os.killpg(os.getpgid(proc.pid), signal.SIGKILL)
        except OSError:
            pass
    try:
        proc.kill()
    except OSError:
        pass
    try:
        proc.wait(timeout=5)
    except (subprocess.TimeoutExpired, OSError):
        pass


def execute_run(
    config: dict[str, Any],
    case: dict[str, Any],
    case_order: int,
    spec: dict[str, Any],
    session_dir: Path,
    include_peer: bool,
    keep_media: bool = False,
) -> dict[str, Any]:
    run_dir = session_dir / case["name"] / spec["run_label"]
    run_dir.mkdir(parents=True, exist_ok=False)
    stdout_path = run_dir / "stdout.log"
    stderr_path = run_dir / "stderr.log"
    summary_path = run_dir / "summary.txt"

    cmd = build_host_command(config, case, spec["seconds"], run_dir)
    env = merged_env(config, case)
    timeout = float(spec["seconds"]) + float(config["timeout_margin_seconds"])

    phone_sampling_cfg = config.get("phone_sampling") or {}
    phone_sampling_enabled = bool(phone_sampling_cfg.get("enabled", False))
    phone_serial: str | None = None
    sensitive_values: list[str] = []
    phone_sampler: PhoneSampler | None = None
    if phone_sampling_enabled:
        phone_serial = resolve_adb_serial(
            str(phone_sampling_cfg.get("adb_serial_env", DEFAULT_PHONE_ADB_SERIAL_ENV))
        )
        if phone_serial:
            sensitive_values.append(phone_serial)
        phone_sampler = PhoneSampler(
            adb_cmd=list(phone_sampling_cfg.get("adb_cmd", DEFAULT_PHONE_ADB_CMD)),
            serial=phone_serial,
            interval_seconds=float(
                phone_sampling_cfg.get(
                    "interval_seconds", DEFAULT_PHONE_INTERVAL_SECONDS
                )
            ),
        )
        phone_sampler.sample_at(0.0)

    host_sampling_cfg = config.get("host_sampling") or {}
    host_sampling_enabled = bool(host_sampling_cfg.get("enabled", False))
    host_interval_seconds = float(
        host_sampling_cfg.get(
            "interval_seconds", DEFAULT_HOST_INTERVAL_SECONDS
        )
    )
    host_warning = (
        detect_host_wrapper_warning(cmd) if host_sampling_enabled else None
    )
    host_sampler: HostSampler | None = None

    started_utc = utc_now_iso()
    t0 = time.monotonic()
    exit_code: int | None = None
    timed_out = False
    spawn_error: str | None = None
    elapsed = 0.0

    if phone_sampler is not None:
        phone_sampler.start(t0)

    try:
        with open(stdout_path, "wb") as out_handle, open(stderr_path, "wb") as err_handle:
            try:
                popen_kwargs: dict[str, Any] = {}
                if os.name == "nt":
                    popen_kwargs["creationflags"] = subprocess.CREATE_NEW_PROCESS_GROUP
                else:
                    popen_kwargs["start_new_session"] = True
                proc = subprocess.Popen(
                    cmd,
                    stdin=subprocess.DEVNULL,
                    stdout=out_handle,
                    stderr=err_handle,
                    cwd=str(REPO_ROOT),
                    env=env,
                    **popen_kwargs,
                )
                if host_sampling_enabled:
                    host_sampler = HostSampler(
                        proc.pid, host_interval_seconds
                    )
                    host_sampler.start(t0)
                try:
                    exit_code = proc.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    timed_out = True
                    _terminate_process_tree(proc)
                    try:
                        exit_code = proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        exit_code = None
            except OSError as exc:
                spawn_error = f"failed to start host command: {exc}"
            elapsed = round(max(time.monotonic() - t0, 0.0001), 4)
    finally:
        if phone_sampler is not None:
            phone_sampler.stop_and_join()
        if host_sampler is not None:
            host_sampler.stop_and_join()

    phone_metrics: dict[str, Any] | None = None
    phone_csv_write_error: str | None = None
    if phone_sampler is not None:
        phone_sampler.sample_at(elapsed)
        phone_samples = phone_sampler.samples()
        try:
            write_phone_battery_csv(run_dir / "phone_battery.csv", phone_samples)
        except OSError as exc:
            phone_csv_write_error = f"could not write phone_battery.csv: {exc}"
        phone_metrics = compute_phone_metrics(phone_samples, elapsed)
    finished_utc = utc_now_iso()

    summary_text: str | None = None
    source: str | None = None
    parsed: dict[str, Any] = {}
    read_error: str | None = None
    source_peer_names: list[str] = []

    if summary_path.exists():
        try:
            raw_summary = _read_text(summary_path)
            parsed_file = parse_summary(raw_summary)
            if parsed_file.get("peer_name") and parsed_file["peer_name"] not in source_peer_names:
                source_peer_names.append(parsed_file["peer_name"])
            if has_summary_fields(parsed_file):
                summary_text = raw_summary
                source = "summary.txt"
                parsed = parsed_file
        except OSError as exc:
            read_error = f"could not read summary.txt: {exc}"

    if not parsed:
        try:
            raw_stdout = _read_text(stdout_path)
        except OSError as exc:
            raw_stdout = ""
            read_error = read_error or f"could not read stdout.log: {exc}"
        block = extract_summary_from_stdout(raw_stdout)
        if block:
            parsed_stdout = parse_summary(block)
            if parsed_stdout.get("peer_name") and parsed_stdout["peer_name"] not in source_peer_names:
                source_peer_names.append(parsed_stdout["peer_name"])
            if has_summary_fields(parsed_stdout):
                summary_text = block
                source = "stdout"
                parsed = parsed_stdout

    stop_reason = str(parsed.get("stop_reason", "")).lower() if parsed else ""
    if timed_out:
        status = "timeout"
        error = f"host timed out after {timeout:g}s and was terminated"
    elif spawn_error:
        status = "failed"
        error = spawn_error
    elif not parsed:
        if exit_code not in (0, None):
            status = "failed"
            error = (
                f"host exited with code {exit_code} and produced no parseable summary"
            )
        else:
            status = "missing_summary"
            error = "host produced no parseable summary (summary.txt or stdout)"
        if read_error:
            error = f"{error}: {read_error}"
    elif exit_code != 0:
        status = "failed"
        error = f"host exited with code {exit_code}"
    elif stop_reason == "error":
        status = "failed"
        error = "host reported stop_reason=error"
    else:
        status = "ok"
        error = None

    peer_name = parsed.get("peer_name")
    forbidden: list[str] = []
    if not include_peer:
        for candidate in source_peer_names + ([peer_name] if peer_name else []):
            if candidate and candidate not in forbidden:
                forbidden.append(candidate)

    if phone_metrics is not None:
        phone_error = phone_metrics.get("phone_sampler_error")
        if phone_csv_write_error:
            phone_error = (
                f"{phone_error}; {phone_csv_write_error}" if phone_error else phone_csv_write_error
            )
        if phone_error:
            phone_metrics["phone_sampler_error"] = sanitize_text(
                str(phone_error), include_peer, forbidden, sensitive_values
            )
        else:
            phone_metrics["phone_sampler_error"] = None

    host_metrics: dict[str, Any] | None = None
    if host_sampling_enabled:
        raw_host_samples = (
            host_sampler.samples() if host_sampler is not None else []
        )
        host_samples: list[dict[str, Any]] = []
        for sample in raw_host_samples:
            clean_sample = dict(sample)
            if (
                isinstance(clean_sample.get("error"), str)
                and clean_sample["error"]
            ):
                clean_sample["error"] = sanitize_text(
                    clean_sample["error"],
                    include_peer,
                    forbidden,
                    sensitive_values,
                )
            host_samples.append(clean_sample)
        if host_sampler is not None:
            host_metrics = compute_host_metrics(
                host_samples, warning=host_warning
            )
        else:
            host_metrics = compute_host_metrics([], warning=host_warning)
            host_metrics["host_sampler_error"] = (
                "host process did not start; no resource samples collected"
            )
        host_csv_write_error: str | None = None
        try:
            write_host_resources_csv(
                run_dir / "host_resources.csv", host_samples
            )
        except OSError as exc:
            host_csv_write_error = (
                f"could not write host_resources.csv: {exc}"
            )
        host_error = host_metrics.get("host_sampler_error")
        if host_csv_write_error:
            host_error = (
                f"{host_error}; {host_csv_write_error}"
                if host_error
                else host_csv_write_error
            )
        if host_error:
            host_metrics["host_sampler_error"] = sanitize_text(
                str(host_error), include_peer, forbidden, sensitive_values
            )
        else:
            host_metrics["host_sampler_error"] = None
        if host_metrics.get("host_sampler_warning"):
            host_metrics["host_sampler_warning"] = sanitize_text(
                str(host_metrics["host_sampler_warning"]),
                include_peer,
                forbidden,
                sensitive_values,
            )

    if summary_text is not None:
        sanitized_summary = sanitize_text(
            summary_text, include_peer, forbidden, sensitive_values
        )
        _write_text(summary_path, sanitized_summary)
    elif summary_path.exists():
        try:
            raw_summary = _read_text(summary_path)
        except OSError:
            raw_summary = ""
        _write_text(
            summary_path,
            sanitize_text(raw_summary, include_peer, forbidden, sensitive_values),
        )

    for log_path in (stdout_path, stderr_path):
        try:
            raw_log = _read_text(log_path)
        except OSError:
            raw_log = ""
        _write_text(
            log_path,
            sanitize_text(raw_log, include_peer, forbidden, sensitive_values),
        )

    if not keep_media:
        preserved = {
            "stdout.log",
            "stderr.log",
            "summary.txt",
            "phone_battery.csv",
            "host_resources.csv",
        }
        for child in run_dir.iterdir():
            if child.is_file() and child.name not in preserved:
                try:
                    child.unlink()
                except OSError:
                    pass

    if error:
        error = sanitize_text(error, include_peer, forbidden, sensitive_values)

    row: dict[str, Any] = {
        "harness_version": HARNESS_VERSION,
        "case_name": case["name"],
        "case_order": case_order,
        "run_label": spec["run_label"],
        "run_index": spec["run_index"],
        "run_order": spec["run_order"],
        "warmup": spec["warmup"],
        "started_utc": started_utc,
        "finished_utc": finished_utc,
        "elapsed_seconds": elapsed,
        "requested_duration_seconds": spec["seconds"],
        "exit_code": exit_code,
        "status": status,
        "error": error,
        "summary_source": source,
        "connect": case["connect"],
        "codec": case["codec"],
        "width": case["width"],
        "height": case["height"],
        "fps": case["fps"],
        "audio": case["audio"],
        "video_sink": case["video_sink"],
        "video_decoder": case["video_decoder"],
        "decoder": case["decoder"],
        "audio_output": case["audio_output"],
        "profile_latency": bool(case.get("profile_latency", False)),
        "tags": list(case["tags"]),
        "phone_sampling_enabled": phone_sampling_enabled,
        "host_sampling_enabled": host_sampling_enabled,
        "metadata": copy.deepcopy(config.get("metadata", {})),
        "case_metadata": copy.deepcopy(case.get("metadata", {})),
    }
    for key in REQUIRED_NULL_KEYS:
        row[key] = None

    row.update(parse_selected_format(parsed.get("selected_format")))
    row.update(compute_metrics(parsed, elapsed))

    for key, value in parsed.items():
        if key == "peer_name":
            if include_peer and value:
                row["peer_name"] = value
            continue
        row[key] = value

    if phone_metrics is not None:
        row.update(phone_metrics)
    if host_metrics is not None:
        row.update(host_metrics)

    return row


# ---------------------------------------------------------------------------
# Output writers
# ---------------------------------------------------------------------------


def flatten_metadata(prefix: str, value: dict[str, Any], out: dict[str, Any]) -> None:
    for raw_key, child in value.items():
        safe = re.sub(r"[^A-Za-z0-9_]+", "_", str(raw_key)).strip("_") or "key"
        key = f"{prefix}{safe}"
        if isinstance(child, dict):
            flatten_metadata(f"{key}_", child, out)
        elif isinstance(child, list):
            out[key] = json.dumps(
                child, ensure_ascii=False, sort_keys=True, separators=(",", ":")
            )
        else:
            out[key] = child


def flat_row_for_csv(row: dict[str, Any]) -> dict[str, Any]:
    flat = {key: value for key, value in row.items() if key not in ("metadata", "case_metadata")}
    metadata = row.get("metadata") or {}
    if metadata:
        flatten_metadata("meta_", metadata, flat)
    case_metadata = row.get("case_metadata") or {}
    if case_metadata:
        flatten_metadata("case_meta_", case_metadata, flat)
    return flat


def csv_value(value: Any, key: str | None = None) -> str:
    if value is None:
        return ""
    if isinstance(value, bool):
        return "true" if value else "false"
    if key == "tags" and isinstance(value, list):
        return ";".join(str(item) for item in value)
    if isinstance(value, (dict, list)):
        return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    return str(value)


def write_runs_csv(path: Path, rows: list[dict[str, Any]]) -> None:
    flats = [flat_row_for_csv(row) for row in rows]
    columns = list(CSV_BASE_COLUMNS)
    seen = set(columns)
    for flat in flats:
        for key in flat:
            if key not in seen:
                columns.append(key)
                seen.add(key)

    with open(path, "w", encoding="utf-8", newline="") as handle:
        writer = csv.DictWriter(
            handle,
            fieldnames=columns,
            extrasaction="ignore",
            lineterminator="\n",
        )
        writer.writeheader()
        for flat in flats:
            writer.writerow(
                {key: csv_value(flat.get(key), key) for key in columns}
            )


def write_phone_battery_csv(path: Path, samples: list[dict[str, Any]]) -> None:
    with open(path, "w", encoding="utf-8", newline="") as handle:
        writer = csv.DictWriter(
            handle,
            fieldnames=PHONE_SAMPLE_CSV_COLUMNS,
            extrasaction="ignore",
            lineterminator="\n",
        )
        writer.writeheader()
        for sample in samples:
            writer.writerow(
                {
                    key: csv_value(sample.get(key), key)
                    for key in PHONE_SAMPLE_CSV_COLUMNS
                }
            )


def write_host_resources_csv(path: Path, samples: list[dict[str, Any]]) -> None:
    with open(path, "w", encoding="utf-8", newline="") as handle:
        writer = csv.DictWriter(
            handle,
            fieldnames=HOST_SAMPLE_CSV_COLUMNS,
            extrasaction="ignore",
            lineterminator="\n",
        )
        writer.writeheader()
        for sample in samples:
            writer.writerow(
                {
                    key: csv_value(sample.get(key), key)
                    for key in HOST_SAMPLE_CSV_COLUMNS
                }
            )


def _fmt_metric(value: float | None, digits: int = 2) -> str:
    if value is None:
        return "n/a"
    return f"{value:.{digits}f}"


def _md_cell(value: Any) -> str:
    return str(value).replace("|", "\\|").replace("\n", " ")


def build_summary_md(
    config: dict[str, Any],
    rows: list[dict[str, Any]],
    metadata: dict[str, Any],
) -> str:
    total, warmup_total, measured_total = total_plan_counts(config)
    status_counts: dict[str, int] = {}
    for row in rows:
        status_counts[row["status"]] = status_counts.get(row["status"], 0) + 1
    status_text = ", ".join(
        f"{key}={value}" for key, value in sorted(status_counts.items())
    ) or "none"
    phone_cfg = config.get("phone_sampling", {})
    phone_enabled = bool(phone_cfg.get("enabled", False))
    phone_interval = float(
        phone_cfg.get("interval_seconds", DEFAULT_PHONE_INTERVAL_SECONDS)
    )
    phone_state_text = (
        f"enabled (interval={format_number(phone_interval)}s)"
        if phone_enabled
        else "disabled"
    )
    host_cfg = config.get("host_sampling", {})
    host_enabled = bool(host_cfg.get("enabled", False))
    host_interval = float(
        host_cfg.get("interval_seconds", DEFAULT_HOST_INTERVAL_SECONDS)
    )
    host_state_text = (
        f"enabled (interval={format_number(host_interval)}s)"
        if host_enabled
        else "disabled"
    )
    show_phone_cols = any(row.get("phone_sampling_enabled") for row in rows)
    show_host_cols = any(row.get("host_sampling_enabled") for row in rows)
    show_latency_cols = any(
        row.get(key) is not None for row in rows for key in LATENCY_COLUMNS
    )
    header_cells = [
        "Case",
        "Factors",
        "Runs (measured/warm-up)",
        "fps_decoded median",
        "fps_decoded mean",
        "frame_drop_pct median",
        "decode errors",
    ]
    if show_phone_cols:
        header_cells.append("Phone battery/temp (median)")
    if show_host_cols:
        header_cells.append("Host CPU/RAM (median)")
    if show_latency_cols:
        header_cells.append(
            "Host latency p95 ms (median; rx_to_decode/rx_to_publish)"
        )
    header_cells.append("Status")
    table_header = "| " + " | ".join(header_cells) + " |"
    table_separator = "|" + "|".join("---" for _ in header_cells) + "|"

    lines = [
        "# phone-as-webcam benchmark summary",
        "",
        f"- Session: {metadata.get('session_id', '')}",
        f"- Started (UTC): {metadata.get('started_utc')}",
        f"- Finished (UTC): {metadata.get('finished_utc')}",
        f"- Harness version: {metadata.get('harness_version')}",
        f"- Git commit: {metadata.get('git_commit') or 'unavailable'}"
        f" (dirty={metadata.get('git_dirty')})",
        f"- Cases: {len(config['cases'])}; planned runs: {total}"
        f" (warm-up: {warmup_total}, measured: {measured_total}); recorded rows: {len(rows)}",
        f"- Status counts: {status_text}",
        f"- Peer names: {'included (--include-peer)' if metadata.get('include_peer') else 'excluded'}",
        f"- Raw media dumps: {'kept (--keep-media)' if metadata.get('keep_media') else 'discarded after each run'}",
        f"- Phone sampling: {phone_state_text}",
        f"- Host sampling: {host_state_text}",
        "",
        "## Per-case aggregate",
        "",
        "Measured runs only (warm-up runs are discarded). Metrics use rows with status `ok`; "
        "decode errors are the sum of `video_decode_errors` and `audio_decode_errors`.",
        "",
        table_header,
        table_separator,
    ]

    for case in config["cases"]:
        name = case["name"]
        case_rows = [row for row in rows if row["case_name"] == name]
        measured = [row for row in case_rows if not row["warmup"]]
        warmups = [row for row in case_rows if row["warmup"]]
        ok_measured = [row for row in measured if row["status"] == "ok"]

        fps_values = [
            float(row["fps_decoded"])
            for row in ok_measured
            if isinstance(row.get("fps_decoded"), (int, float))
        ]
        drop_values = [
            float(row["frame_drop_pct"])
            for row in ok_measured
            if isinstance(row.get("frame_drop_pct"), (int, float))
        ]
        error_count = 0
        for row in measured:
            for key in ("video_decode_errors", "audio_decode_errors"):
                value = row.get(key)
                if isinstance(value, (int, float)) and not isinstance(value, bool):
                    error_count += int(value)

        counts: dict[str, int] = {}
        for row in case_rows:
            counts[row["status"]] = counts.get(row["status"], 0) + 1
        if case_rows and all(row["status"] == "ok" for row in case_rows):
            overall = "ok"
        elif case_rows and not any(row["status"] == "ok" for row in case_rows):
            overall = "failed"
        else:
            overall = "partial"
        status_cell = f"{overall} " + ", ".join(
            f"{key}={value}" for key, value in sorted(counts.items())
        )

        factors = (
            f"codec={case['codec']} {case['width']}x{case['height']}@"
            f"{format_number(case['fps'])} audio={case['audio']} "
            f"sink={case['video_sink']} decoder={case['decoder']}/{case['video_decoder']} "
            f"audio_out={case['audio_output']}"
        )
        median_fps = statistics.median(fps_values) if fps_values else None
        mean_fps = statistics.mean(fps_values) if fps_values else None
        median_drop = statistics.median(drop_values) if drop_values else None

        phone_cell: str | None = None
        if show_phone_cols:
            phone_delta = [
                float(row["phone_battery_delta_pct"])
                for row in ok_measured
                if isinstance(row.get("phone_battery_delta_pct"), (int, float))
                and not isinstance(row.get("phone_battery_delta_pct"), bool)
            ]
            phone_trend = [
                float(row["phone_battery_trend_pct_per_min"])
                for row in ok_measured
                if isinstance(row.get("phone_battery_trend_pct_per_min"), (int, float))
                and not isinstance(row.get("phone_battery_trend_pct_per_min"), bool)
            ]
            phone_temp_max = [
                float(row["phone_temp_max_c"])
                for row in ok_measured
                if isinstance(row.get("phone_temp_max_c"), (int, float))
                and not isinstance(row.get("phone_temp_max_c"), bool)
            ]
            median_delta = statistics.median(phone_delta) if phone_delta else None
            median_trend = statistics.median(phone_trend) if phone_trend else None
            median_temp_max = (
                statistics.median(phone_temp_max) if phone_temp_max else None
            )
            phone_cell = (
                f"delta={_fmt_metric(median_delta, 1)}%, "
                f"trend={_fmt_metric(median_trend, 2)}%/min, "
                f"Tmax={_fmt_metric(median_temp_max, 1)}C"
            )

        host_cell: str | None = None
        if show_host_cols:
            host_cpu_mean = [
                float(row["host_cpu_pct_mean"])
                for row in ok_measured
                if isinstance(row.get("host_cpu_pct_mean"), (int, float))
                and not isinstance(row.get("host_cpu_pct_mean"), bool)
            ]
            host_cpu_max = [
                float(row["host_cpu_pct_max"])
                for row in ok_measured
                if isinstance(row.get("host_cpu_pct_max"), (int, float))
                and not isinstance(row.get("host_cpu_pct_max"), bool)
            ]
            host_rss_peak = [
                float(row["host_rss_mb_peak"])
                for row in ok_measured
                if isinstance(row.get("host_rss_mb_peak"), (int, float))
                and not isinstance(row.get("host_rss_mb_peak"), bool)
            ]
            median_cpu_mean = (
                statistics.median(host_cpu_mean) if host_cpu_mean else None
            )
            median_cpu_max = (
                statistics.median(host_cpu_max) if host_cpu_max else None
            )
            median_rss_peak = (
                statistics.median(host_rss_peak) if host_rss_peak else None
            )
            host_cell = (
                f"CPU mean={_fmt_metric(median_cpu_mean, 1)}%, "
                f"CPU max={_fmt_metric(median_cpu_max, 1)}%, "
                f"RSS peak={_fmt_metric(median_rss_peak, 1)}MB"
            )

        latency_cell: str | None = None
        if show_latency_cols:
            rx_to_decode_p95 = [
                float(row["latency_rx_to_decode_p95"])
                for row in ok_measured
                if isinstance(row.get("latency_rx_to_decode_p95"), (int, float))
                and not isinstance(row.get("latency_rx_to_decode_p95"), bool)
            ]
            rx_to_publish_p95 = [
                float(row["latency_rx_to_publish_p95"])
                for row in ok_measured
                if isinstance(row.get("latency_rx_to_publish_p95"), (int, float))
                and not isinstance(row.get("latency_rx_to_publish_p95"), bool)
            ]
            median_rx_to_decode = (
                statistics.median(rx_to_decode_p95)
                if rx_to_decode_p95
                else None
            )
            median_rx_to_publish = (
                statistics.median(rx_to_publish_p95)
                if rx_to_publish_p95
                else None
            )
            latency_cell = (
                f"rx_to_decode={_fmt_metric(median_rx_to_decode, 3)}, "
                f"rx_to_publish={_fmt_metric(median_rx_to_publish, 3)}"
            )

        cells = [
            name,
            factors,
            f"{len(measured)}/{len(warmups)}",
            _fmt_metric(median_fps),
            _fmt_metric(mean_fps),
            _fmt_metric(median_drop),
            str(error_count),
        ]
        if phone_cell is not None:
            cells.append(phone_cell)
        if host_cell is not None:
            cells.append(host_cell)
        if latency_cell is not None:
            cells.append(latency_cell)
        cells.append(status_cell)
        lines.append("| " + " | ".join(_md_cell(cell) for cell in cells) + " |")

    metric_lines = [
        "Metric definitions: `fps_decoded = video_decoded / elapsed_seconds`, "
        "`fps_published = video_published / elapsed_seconds`, "
        "`frame_drop_pct = video_skipped / video_processed * 100`, "
        "`sink_drop_pct = video_dropped_sink / video_decoded * 100`, "
        "`decode_error_pct = video_decode_errors / video_processed * 100`, "
        "`bitrate_kbps = rx_bytes * 8 / elapsed_seconds / 1000`.",
    ]
    if show_phone_cols:
        metric_lines.extend(
            [
                "",
                "Phone metrics (optional ADB `dumpsys battery` samples): "
                "`phone_battery_delta_pct = end - start` (negative while discharging), "
                "`phone_battery_trend_pct_per_min = delta / (elapsed_seconds / 60)` "
                "when `elapsed_seconds >= 60` (else n/a), `phone_temp_*` are battery "
                "temperature in deg C; the table shows medians over measured `ok` runs.",
            ]
        )
    if show_host_cols:
        metric_lines.extend(
            [
                "",
                "Host metrics (optional process-tree sampling): "
                "`host_cpu_pct = max(cpu_time_delta, 0) / wall_delta * 100` "
                "(100 = one logical core fully used; all threads included; may exceed "
                "100 on multicore/threaded processes), `host_cpu_time_total_s` = sum of "
                "positive process-tree CPU-time deltas over consecutive successful "
                "samples, `host_rss_mb_*` = resident working set in MiB; the table "
                "shows medians over measured `ok` runs of per-run CPU mean/max and "
                "peak RSS. Runs with fewer than two CPU samples have null CPU "
                "percentages/CPU time.",
            ]
        )
        host_warnings = sorted(
            {
                str(row.get("host_sampler_warning"))
                for row in rows
                if row.get("host_sampler_warning")
            }
        )
        if host_warnings:
            metric_lines.extend(
                ["", "Host sampler warnings: " + "; ".join(host_warnings)]
            )
    if show_latency_cols:
        metric_lines.extend(
            [
                "",
                "Host-side latency metrics (`--profile-latency`; host monotonic "
                "timers only, not glass-to-glass): `latency_<stage>_*` columns are "
                "milliseconds (`_n` is sample count; p50/p95/p99 are nearest-rank "
                "histogram bucket estimates, mean/max are exact); the table shows "
                "medians over measured `ok` runs of per-run "
                "`latency_rx_to_decode_p95` and `latency_rx_to_publish_p95`. "
                "Stages can have different `n` due to frame drops or publish "
                "failures; `video_sink=none` omits handoff/sink/publish stages.",
            ]
        )
    lines.extend(["", *metric_lines, ""])
    return "\n".join(lines)


def get_git_info() -> tuple[str | None, bool | None]:
    try:
        commit = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=str(REPO_ROOT),
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        if commit.returncode != 0:
            return None, None
        status = subprocess.run(
            ["git", "status", "--porcelain"],
            cwd=str(REPO_ROOT),
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        dirty = bool(status.stdout.strip()) if status.returncode == 0 else None
        return commit.stdout.strip() or None, dirty
    except (OSError, subprocess.SubprocessError):
        return None, None


def build_metadata(
    config: dict[str, Any],
    config_path: Path,
    session_id: str,
    started_utc: str,
    finished_utc: str,
    rows: list[dict[str, Any]],
    include_peer: bool,
    only: list[str] | None,
    tags: list[str] | None,
    out_override: str | None,
    keep_media: bool = False,
) -> dict[str, Any]:
    commit, dirty = get_git_info()
    by_status: dict[str, int] = {}
    for row in rows:
        by_status[row["status"]] = by_status.get(row["status"], 0) + 1
    counts = {
        "cases": len(config["cases"]),
        "total_runs": len(rows),
        "warmup_runs": sum(1 for row in rows if row["warmup"]),
        "measured_runs": sum(1 for row in rows if not row["warmup"]),
        "by_status": dict(sorted(by_status.items())),
    }
    phone_cfg = config.get("phone_sampling", {})
    host_cfg = config.get("host_sampling", {})
    return {
        "harness_version": HARNESS_VERSION,
        "session_id": session_id,
        "started_utc": started_utc,
        "finished_utc": finished_utc,
        "platform": {
            "system": platform.system(),
            "release": platform.release(),
            "version": platform.version(),
            "machine": platform.machine(),
            "processor": platform.processor(),
            "platform": platform.platform(),
        },
        "python_version": platform.python_version(),
        "python_implementation": platform.python_implementation(),
        "git_commit": commit,
        "git_dirty": dirty,
        "include_peer": include_peer,
        "keep_media": keep_media,
        "phone_sampling": {
            "enabled": bool(phone_cfg.get("enabled", False)),
            "interval_seconds": float(
                phone_cfg.get("interval_seconds", DEFAULT_PHONE_INTERVAL_SECONDS)
            ),
        },
        "host_sampling": {
            "enabled": bool(host_cfg.get("enabled", False)),
            "interval_seconds": float(
                host_cfg.get("interval_seconds", DEFAULT_HOST_INTERVAL_SECONDS)
            ),
        },
        "profile_latency": bool(config.get("profile_latency", False)),
        "config_file_name": config_path.name,
        "filters": {"only": list(only or []), "tags": list(tags or [])},
        "out_override": out_override,
        "config_snapshot": copy.deepcopy(config),
        "counts": counts,
    }


def write_session_outputs(
    session_dir: Path,
    config: dict[str, Any],
    rows: list[dict[str, Any]],
    metadata: dict[str, Any],
) -> None:
    _write_text(
        session_dir / "runs.json",
        json.dumps(rows, ensure_ascii=False, indent=2) + "\n",
    )
    write_runs_csv(session_dir / "runs.csv", rows)
    _write_text(
        session_dir / "metadata.json",
        json.dumps(metadata, ensure_ascii=False, indent=2) + "\n",
    )
    _write_text(
        session_dir / "summary.md",
        build_summary_md(config, rows, metadata),
    )


# ---------------------------------------------------------------------------
# Dry-run, list, and matrix execution
# ---------------------------------------------------------------------------


def phone_sampling_summary_text(config: dict[str, Any]) -> str:
    phone_cfg = config.get("phone_sampling", {})
    if not phone_cfg.get("enabled", False):
        return "disabled"
    interval = float(
        phone_cfg.get("interval_seconds", DEFAULT_PHONE_INTERVAL_SECONDS)
    )
    serial_env = phone_cfg.get(
        "adb_serial_env", DEFAULT_PHONE_ADB_SERIAL_ENV
    )
    return (
        f"enabled (interval_seconds={format_number(interval)}, "
        f"serial_env={serial_env}; serial value read only from that env var)"
    )


def host_sampling_summary_text(config: dict[str, Any]) -> str:
    host_cfg = config.get("host_sampling", {})
    if not host_cfg.get("enabled", False):
        return "disabled"
    interval = float(
        host_cfg.get("interval_seconds", DEFAULT_HOST_INTERVAL_SECONDS)
    )
    return f"enabled (interval_seconds={format_number(interval)})"


def print_list(config: dict[str, Any], out_root: Path) -> None:
    total, warmup_total, measured_total = total_plan_counts(config)
    print(f"Cases: {len(config['cases'])}")
    print(f"Output root: {out_root}")
    print(
        f"Planned runs: {total} (warm-up={warmup_total}, measured={measured_total})"
    )
    print(f"Phone sampling: {phone_sampling_summary_text(config)}")
    print(f"Host sampling: {host_sampling_summary_text(config)}")
    for case in config["cases"]:
        runs = case["warmup_runs"] + case["repeats"]
        tags = ",".join(case["tags"]) or "-"
        print(
            f"- {case['name']}: total_runs={runs} "
            f"(warmup_runs={case['warmup_runs']} x {case['warmup_seconds']}s, "
            f"repeats={case['repeats']} x {case['duration_seconds']}s); "
            f"{case_factors_text(case)}; connect={case['connect']}; tags={tags}"
        )


def print_dry_run(
    config: dict[str, Any],
    session_dir: Path,
    include_peer: bool,
) -> None:
    total, warmup_total, measured_total = total_plan_counts(config)
    margin = float(config["timeout_margin_seconds"])
    print("DRY RUN: no host processes will be started.")
    print(f"Planned session directory: {session_dir}")
    print(f"Include peer_name: {include_peer}")
    print(f"Phone sampling: {phone_sampling_summary_text(config)}")
    print(f"Host sampling: {host_sampling_summary_text(config)}")
    print(
        f"Planned runs: {total} (warm-up={warmup_total}, measured={measured_total})"
    )
    for case_index, case in enumerate(config["cases"], 1):
        runs = make_schedule(case)
        print()
        print(f"[case {case_index}/{len(config['cases'])}] {case['name']}")
        print(f"  factors: {case_factors_text(case)} connect={case['connect']}")
        print(f"  tags: {','.join(case['tags']) or '-'}")
        merged = dict(config.get("env", {}))
        merged.update(case.get("env", {}))
        if merged:
            env_text = " ".join(f"{key}={value}" for key, value in sorted(merged.items()))
            print(f"  env: {env_text}")
        for spec in runs:
            run_dir = session_dir / case["name"] / spec["run_label"]
            cmd = build_host_command(config, case, spec["seconds"], run_dir)
            timeout = float(spec["seconds"]) + margin
            print(
                f"  [{spec['run_label']}] run_index={spec['run_index']} "
                f"warmup={str(spec['warmup']).lower()} "
                f"seconds={spec['seconds']} timeout={timeout:g}s"
            )
            print(f"    cmd: {format_command(cmd)}")


def run_matrix(
    config: dict[str, Any],
    session_dir: Path,
    include_peer: bool,
    config_path: Path,
    only: list[str] | None,
    tags: list[str] | None,
    out_override: str | None,
    keep_media: bool = False,
) -> tuple[list[dict[str, Any]], dict[str, Any]]:
    started_utc = utc_now_iso()
    rows: list[dict[str, Any]] = []
    case_count = len(config["cases"])
    jsonl_path = session_dir / "runs.jsonl"
    with open(jsonl_path, "w", encoding="utf-8", newline="\n") as jsonl:
        for case_index, case in enumerate(config["cases"], 1):
            for spec in make_schedule(case):
                row = execute_run(
                    config,
                    case,
                    case_index,
                    spec,
                    session_dir,
                    include_peer,
                    keep_media,
                )
                rows.append(row)
                jsonl.write(json.dumps(row, ensure_ascii=False) + "\n")
                jsonl.flush()
                print(
                    f"[{case_index}/{case_count}] {case['name']} {spec['run_label']} "
                    f"status={row['status']} elapsed={row['elapsed_seconds']}s"
                )
    finished_utc = utc_now_iso()
    metadata = build_metadata(
        config,
        config_path,
        session_dir.name,
        started_utc,
        finished_utc,
        rows,
        include_peer,
        only,
        tags,
        out_override,
        keep_media,
    )
    write_session_outputs(session_dir, config, rows, metadata)
    return rows, metadata


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def parse_args(argv: list[str] | None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        prog="bench.py",
        description=(
            "Run a phone-as-webcam benchmark matrix and write derived metrics "
            "from host run summaries."
        ),
    )
    parser.add_argument(
        "--config",
        metavar="PATH",
        default=None,
        help="JSON matrix config (default: matrix.example.json next to bench.py)",
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--dry-run",
        action="store_true",
        help="Print the planned run commands without executing the host",
    )
    mode.add_argument(
        "--list",
        action="store_true",
        help="List cases and planned run counts without executing the host",
    )
    parser.add_argument(
        "--out",
        metavar="DIR",
        default=None,
        help="Output root override (resolved relative to the current directory)",
    )
    parser.add_argument(
        "--only",
        metavar="CASE",
        action="append",
        default=None,
        help="Run only the named case (repeatable)",
    )
    parser.add_argument(
        "--tag",
        metavar="TAG",
        action="append",
        default=None,
        help="Run only cases carrying the tag (repeatable; any matching tag)",
    )
    parser.add_argument(
        "--include-peer",
        action="store_true",
        help=(
            "Opt in to storing peer_name in results/logs (default: excluded "
            "for privacy)"
        ),
    )
    parser.add_argument(
        "--keep-media",
        action="store_true",
        help=(
            "Keep raw host dump files (video/audio) in run directories; "
            "default removes everything except logs and summary.txt"
        ),
    )
    parser.add_argument(
        "--version",
        action="version",
        version=f"%(prog)s {HARNESS_VERSION}",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        if args.config:
            config_path = Path(args.config).resolve()
        else:
            config_path = (SCRIPT_DIR / "matrix.example.json").resolve()
        if not config_path.is_file():
            raise ConfigError(f"config file not found: {config_path}")

        config_full = load_config(config_path)
        config = select_cases(config_full, args.only, args.tag)
        if not config["cases"]:
            print("No cases match the requested filters.")
            return 0

        config_dir = config_path.parent
        if args.out:
            out_root = Path(args.out).resolve()
        else:
            out_root = (config_dir / config_full["out_dir"]).resolve()

        now = dt.datetime.now(dt.timezone.utc)
        stamp = now.strftime("%Y%m%dT%H%M%SZ")
        session_dir = _unique_session_dir(out_root, stamp)

        if args.list:
            print_list(config, out_root)
            return 0
        if args.dry_run:
            print_dry_run(config, session_dir, args.include_peer)
            return 0

        session_dir.mkdir(parents=True, exist_ok=False)
        rows, _metadata = run_matrix(
            config,
            session_dir,
            args.include_peer,
            config_path,
            args.only,
            args.tag,
            args.out,
            args.keep_media,
        )
        print(f"Wrote {len(rows)} run row(s) to {session_dir}")
        return 0
    except ConfigError as exc:
        print(f"bench.py: error: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
