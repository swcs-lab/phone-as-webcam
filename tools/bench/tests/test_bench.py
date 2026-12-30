"""Unit and end-to-end tests for the phone-as-webcam benchmark harness."""

from __future__ import annotations

import contextlib
import copy
import csv
import io
import json
import os
import statistics
import subprocess
import sys
import tempfile
import textwrap
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

BENCH_DIR = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCH_DIR))

import bench  # noqa: E402


FAKE_HOST_SOURCE = textwrap.dedent(
    r'''
    import os
    import pathlib
    import sys
    import time


    def main():
        argv = sys.argv[1:]

        def get(flag, default=None):
            if flag in argv:
                index = argv.index(flag)
                if index + 1 < len(argv):
                    return argv[index + 1]
            return default

        dump = get("--dump")
        profile_latency = "--profile-latency" in argv
        seconds = float(get("--seconds", "1"))
        codec = get("--codec", "1")
        width = get("--width", "1280")
        height = get("--height", "720")
        fps = get("--fps", "30")
        audio = get("--audio", "0")
        mode = os.environ.get("FAKE_HOST_MODE", "ok")

        print("fake host starting")
        print(f"profile_latency={str(profile_latency).lower()}")
        print("debug: passcode=dummy-secret-value")
        print("noise: peer says hello to Secret Phone")

        if mode == "hang":
            time.sleep(30)
            return 0
        if mode == "no-summary":
            print("no summary produced")
            return 0
        if mode == "fail":
            print("fake host failed to connect", file=sys.stderr)
            return 2

        sleep_seconds = float(os.environ.get("FAKE_HOST_SLEEP_SECONDS", "0"))
        if sleep_seconds > 0:
            time.sleep(sleep_seconds)

        busy_seconds = float(os.environ.get("FAKE_HOST_BUSY_SECONDS", "0"))
        if busy_seconds > 0:
            alloc_mb = max(int(os.environ.get("FAKE_HOST_ALLOC_MB", "16")), 0)
            buffer = bytearray(alloc_mb * 1024 * 1024)
            for index in range(0, len(buffer), 4096):
                buffer[index] = 1
            deadline = time.monotonic() + busy_seconds
            accumulator = 0
            while time.monotonic() < deadline:
                accumulator = (accumulator * 1103515245 + 12345) & 0xFFFFFFFF
            if accumulator == -1:
                sys.stdout.write(str(buffer[0]))

        frame_count = int(round(seconds * 30))
        processed = frame_count
        skipped = 2 if frame_count > 4 else 0
        decode_errors = 1 if frame_count > 4 else 0
        decoded = max(0, processed - skipped - decode_errors)
        dropped_sink = min(3, decoded)
        published = decoded - dropped_sink
        rx_bytes = frame_count * 1000 + 500
        rx_frames = frame_count + 5 + 2

        latency_summary = ""
        if profile_latency:
            latency_summary = (
                f"latency: enabled=1 frames={decoded} epochs=1\n"
                f"latency_rx_to_enqueue: n={decoded} p50_ms=0.086 p95_ms=0.241 p99_ms=0.512 mean_ms=0.112 max_ms=1.804\n"
                f"latency_queue_wait: n={decoded} p50_ms=1.204 p95_ms=8.320 p99_ms=12.750 mean_ms=2.880 max_ms=32.100\n"
                f"latency_worker_prep: n={decoded} p50_ms=0.042 p95_ms=0.118 p99_ms=0.204 mean_ms=0.061 max_ms=0.980\n"
                f"latency_decode: n={decoded} p50_ms=4.510 p95_ms=7.210 p99_ms=9.880 mean_ms=4.930 max_ms=18.200\n"
                f"latency_decode_to_handoff: n={decoded} p50_ms=0.058 p95_ms=0.132 p99_ms=0.241 mean_ms=0.077 max_ms=0.650\n"
                f"latency_sink_wait: n={published} p50_ms=0.410 p95_ms=1.310 p99_ms=2.050 mean_ms=0.520 max_ms=6.900\n"
                f"latency_publish: n={published} p50_ms=2.640 p95_ms=3.910 p99_ms=4.720 mean_ms=2.780 max_ms=9.400\n"
                f"latency_rx_to_decode: n={decoded} p50_ms=5.812 p95_ms=18.400 p99_ms=25.100 mean_ms=8.020 max_ms=41.200\n"
                f"latency_rx_to_publish: n={published} p50_ms=9.120 p95_ms=23.700 p99_ms=31.400 mean_ms=12.100 max_ms=55.800\n"
                "latency_startup: connect_to_first_rx_ms=412.500 handshake_to_first_rx_ms=180.200 "
                "connect_to_first_decode_ms=465.000 handshake_to_first_decode_ms=232.700 "
                "connect_to_first_publish_ms=478.400 handshake_to_first_publish_ms=246.100\n"
            )

        summary = (
            "--- session summary ---\n"
            "stop_reason=seconds_elapsed\n"
            f"selected_format={width}x{height}@{fps} codec={codec} audio_enable={audio}\n"
            'peer_name="Secret Phone"\n'
            "phone_battery_last=87%\n"
            f"rx_frames={rx_frames} rx_bytes={rx_bytes}\n"
            f"rx: video={frame_count} (config=1) audio=5 control=2 unknown=0\n"
            f"tx: frames=4 bytes=40 acks={frame_count} challenge_replies=0\n"
            f"video: processed={processed} decoded={decoded} skipped={skipped} "
            "dropped_acks=0 epochs=0 "
            f"decode_errors={decode_errors}\n"
            "queue: max_bytes=2048 dropped_frames=4 overflow_events=1\n"
            "video_sink: shm name=phone_as_webcam_nv12_v1 "
            f"published={published} dropped={dropped_sink} publish_errors=1 resizes=0\n"
            "audio: processed=5 decoded=5 samples=4800 bytes=320 dropped=0 decode_errors=0\n"
            'audio_output: device="Fake Output Device" format=F32 rate=48000 channels=2 '
            "frames=1024 audio_frames=1024 prefill_frames=0 underruns=0 trimmed_samples=0 "
            "trims=0 queue_pushed=5 queue_dropped=1 stream_errors=0\n"
        ) + latency_summary

        if dump and os.environ.get("FAKE_HOST_STDOUT_ONLY") != "1":
            directory = pathlib.Path(dump)
            directory.mkdir(parents=True, exist_ok=True)
            (directory / "summary.txt").write_text(summary, encoding="utf-8")
            (directory / "video.h264").write_bytes(b"fake-raw-video-bytes")
            (directory / "audio_opus.bin").write_bytes(b"fake-raw-audio-bytes")
        sys.stdout.write(summary)
        return 0


    if __name__ == "__main__":
        raise SystemExit(main())
'''
).lstrip()


FAKE_ADB_SOURCE = textwrap.dedent(
    r'''
    import os
    import pathlib
    import sys
    import time

    MODE = __MODE__
    state_path = pathlib.Path(__file__).with_name("fake_adb_state.txt")


    def main():
        if MODE == "fail":
            serial = os.environ.get("PAW_BENCH_ADB_SERIAL", "unknown-serial")
            sys.stderr.write("adb: device '" + serial + "' not found\n")
            return 1
        if MODE == "slow":
            time.sleep(30)
            return 0

        if state_path.exists():
            count = int(state_path.read_text(encoding="utf-8").strip() or "0")
        else:
            count = 0
        state_path.write_text(str(count + 1), encoding="utf-8")
        level = max(1, 87 - count)
        temperature = 320 + count * 5
        sys.stdout.write(
            "Current Battery Service state:\r\n"
            "  AC powered: false\r\n"
            "  USB powered: true\r\n"
            "  Wireless powered: false\r\n"
            "  status: 2\r\n"
            "  present: true\r\n"
            f"  level: {level}\r\n"
            "  scale: 100\r\n"
            "  voltage: 4123\r\n"
            f"  temperature: {temperature}\r\n"
            "  technology: Li-poly\r\n"
        )
        return 0


    if __name__ == "__main__":
        raise SystemExit(main())
    '''
).lstrip()


def minimal_raw_config() -> dict:
    return {
        "connect": "127.0.0.1:14699",
        "cases": [
            {
                "name": "min_case",
                "codec": 1,
                "width": 1280,
                "height": 720,
                "fps": 30,
                "audio": 0,
                "video_sink": "none",
                "decoder": "native",
                "video_decoder": "auto",
                "audio_output": "none",
            }
        ],
    }


def base_config() -> dict:
    return {
        "connect": "127.0.0.1:14699",
        "out_dir": "results",
        "warmup_seconds": 1,
        "warmup_runs": 1,
        "duration_seconds": 1,
        "repeats": 1,
        "timeout_margin_seconds": 15,
        "metadata": {"device": "test-phone"},
        "host_cmd": ["cargo", "run", "-p", "phone-as-webcam-host", "--"],
        "cases": [
            {
                "name": "case_a",
                "codec": 1,
                "width": 1280,
                "height": 720,
                "fps": 30,
                "audio": 0,
                "video_sink": "none",
                "decoder": "native",
                "video_decoder": "auto",
                "audio_output": "none",
                "tags": ["tierA", "h264"],
            }
        ],
    }


def write_fake_host(directory: Path) -> Path:
    path = directory / "fake_host.py"
    path.write_text(FAKE_HOST_SOURCE, encoding="utf-8", newline="\n")
    return path


def write_fake_adb(directory: Path, mode: str = "ok") -> Path:
    path = directory / "fake_adb.py"
    source = FAKE_ADB_SOURCE.replace("__MODE__", repr(mode))
    path.write_text(source, encoding="utf-8", newline="\n")
    return path


def read_jsonl(path: Path) -> list[dict]:
    return [
        json.loads(line)
        for line in path.read_text(encoding="utf-8").splitlines()
        if line.strip()
    ]


class ConfigValidationTests(unittest.TestCase):
    def test_defaults_and_case_overrides(self):
        normalized = bench.validate_config(minimal_raw_config())
        self.assertEqual(normalized["host_cmd"], bench.DEFAULT_HOST_CMD)
        self.assertEqual(normalized["out_dir"], "results")
        self.assertEqual(normalized["warmup_seconds"], 30)
        self.assertEqual(normalized["warmup_runs"], 1)
        self.assertEqual(normalized["duration_seconds"], 60)
        self.assertEqual(normalized["repeats"], 1)
        self.assertEqual(normalized["timeout_margin_seconds"], 60)
        self.assertEqual(normalized["metadata"], {})
        self.assertEqual(normalized["env"], {})
        self.assertEqual(
            normalized["phone_sampling"],
            {
                "enabled": False,
                "adb_cmd": ["adb"],
                "adb_serial_env": "PAW_BENCH_ADB_SERIAL",
                "interval_seconds": 5.0,
            },
        )
        self.assertEqual(
            normalized["host_sampling"],
            {"enabled": False, "interval_seconds": 1.0},
        )
        self.assertFalse(normalized["profile_latency"])
        case = normalized["cases"][0]
        self.assertFalse(case["profile_latency"])
        self.assertEqual(case["repeats"], 1)
        self.assertEqual(case["duration_seconds"], 60)
        self.assertEqual(case["warmup_seconds"], 30)
        self.assertEqual(case["warmup_runs"], 1)
        self.assertEqual(case["extra_args"], [])
        self.assertEqual(case["tags"], [])
        self.assertEqual(case["connect"], "127.0.0.1:14699")

        raw = base_config()
        raw["host_cmd"] = "python fake_host.py --"
        raw["env"] = {"TOP_ENV": "top"}
        raw["metadata"] = {"device": "phone-x", "host": {"os": "test"}}
        case = raw["cases"][0]
        case["connect"] = "192.0.2.10:4699"
        case["repeats"] = 3
        case["duration"] = 25
        case["warmup_seconds"] = 5
        case["warmup_runs"] = 2
        case["audio"] = True
        case["extra_args"] = ["--ack-mode", "receive", "--queue-bytes", "1024"]
        case["env"] = {"CASE_ENV": "case"}
        case["metadata"] = {"note": "case-level"}

        normalized = bench.validate_config(raw)
        self.assertEqual(normalized["host_cmd"], ["python", "fake_host.py", "--"])
        case = normalized["cases"][0]
        self.assertEqual(case["connect"], "192.0.2.10:4699")
        self.assertEqual(case["repeats"], 3)
        self.assertEqual(case["duration_seconds"], 25)
        self.assertEqual(case["warmup_seconds"], 5)
        self.assertEqual(case["warmup_runs"], 2)
        self.assertEqual(case["audio"], 1)
        self.assertEqual(
            case["extra_args"],
            ["--ack-mode", "receive", "--queue-bytes", "1024"],
        )
        self.assertEqual(case["env"], {"CASE_ENV": "case"})
        self.assertEqual(case["metadata"], {"note": "case-level"})
        self.assertEqual(normalized["metadata"]["device"], "phone-x")
        self.assertEqual(normalized["env"], {"TOP_ENV": "top"})

    def test_extra_args_string_is_split(self):
        raw = base_config()
        raw["cases"][0]["extra_args"] = "--ack-mode receive --queue-bytes 2048"
        normalized = bench.validate_config(raw)
        self.assertEqual(
            normalized["cases"][0]["extra_args"],
            ["--ack-mode", "receive", "--queue-bytes", "2048"],
        )

    def test_profile_latency_config_and_host_command(self):
        normalized = bench.validate_config(minimal_raw_config())
        self.assertFalse(normalized["profile_latency"])
        self.assertFalse(normalized["cases"][0]["profile_latency"])

        raw = base_config()
        raw["profile_latency"] = True
        normalized = bench.validate_config(raw)
        self.assertTrue(normalized["profile_latency"])
        self.assertTrue(normalized["cases"][0]["profile_latency"])

        raw = base_config()
        raw["profile_latency"] = True
        raw["cases"][0]["profile_latency"] = False
        normalized = bench.validate_config(raw)
        self.assertTrue(normalized["profile_latency"])
        self.assertFalse(normalized["cases"][0]["profile_latency"])

        raw = base_config()
        raw["profile_latency"] = False
        raw["cases"][0]["profile_latency"] = True
        normalized = bench.validate_config(raw)
        self.assertFalse(normalized["profile_latency"])
        self.assertTrue(normalized["cases"][0]["profile_latency"])

        for value in (1, 0, "true", None, ["yes"]):
            raw = base_config()
            raw["profile_latency"] = value
            with self.subTest(top_level=value):
                with self.assertRaises(bench.ConfigError) as context:
                    bench.validate_config(raw)
                self.assertIn(
                    "profile_latency must be a boolean", str(context.exception)
                )

            raw = base_config()
            raw["cases"][0]["profile_latency"] = value
            with self.subTest(case_level=value):
                with self.assertRaises(bench.ConfigError) as context:
                    bench.validate_config(raw)
                self.assertIn(
                    "profile_latency must be a boolean", str(context.exception)
                )

        for tokens in (["--profile-latency"], ["--profile-latency=1"]):
            raw = base_config()
            raw["cases"][0]["extra_args"] = tokens
            with self.subTest(extra_args=tokens):
                with self.assertRaises(bench.ConfigError) as context:
                    bench.validate_config(raw)
                self.assertIn(
                    "must not override harness-managed flag",
                    str(context.exception),
                )

        config = bench.validate_config(minimal_raw_config())
        case = config["cases"][0]
        run_dir = Path("run-dir")
        base_cmd = [
            *config["host_cmd"],
            "--connect",
            "127.0.0.1:14699",
            "--width",
            "1280",
            "--height",
            "720",
            "--fps",
            "30",
            "--codec",
            "1",
            "--audio",
            "0",
            "--seconds",
            "60",
            "--video-sink",
            "none",
            "--decoder",
            "native",
            "--video-decoder",
            "auto",
            "--audio-output",
            "none",
            "--dump",
            str(run_dir),
        ]
        self.assertEqual(
            bench.build_host_command(config, case, 60, run_dir), base_cmd
        )
        enabled_case = copy.deepcopy(case)
        enabled_case["profile_latency"] = True
        self.assertEqual(
            bench.build_host_command(config, enabled_case, 60, run_dir),
            [*base_cmd, "--profile-latency"],
        )
        enabled_case["extra_args"] = ["--ack-mode", "receive"]
        self.assertEqual(
            bench.build_host_command(config, enabled_case, 60, run_dir),
            [*base_cmd, "--profile-latency", "--ack-mode", "receive"],
        )

    def test_host_sampling_config_normalization(self):
        raw = base_config()
        raw["host_sampling"] = {"enabled": True, "interval_seconds": 0.25}
        normalized = bench.validate_config(raw)
        self.assertEqual(
            normalized["host_sampling"],
            {"enabled": True, "interval_seconds": 0.25},
        )

        raw = base_config()
        raw["host_sampling"] = {"enabled": True}
        normalized = bench.validate_config(raw)
        self.assertEqual(
            normalized["host_sampling"],
            {"enabled": True, "interval_seconds": 1.0},
        )

        raw = base_config()
        raw["host_sampling"] = {"enabled": False, "interval_seconds": 2}
        normalized = bench.validate_config(raw)
        self.assertEqual(
            normalized["host_sampling"],
            {"enabled": False, "interval_seconds": 2.0},
        )

    def test_phone_sampling_config_normalization(self):
        raw = base_config()
        raw["phone_sampling"] = {
            "enabled": True,
            "adb_cmd": "python fake_adb.py --",
            "adb_serial_env": "MY_ADB_SERIAL",
            "interval_seconds": 0.25,
        }
        normalized = bench.validate_config(raw)
        self.assertEqual(
            normalized["phone_sampling"],
            {
                "enabled": True,
                "adb_cmd": ["python", "fake_adb.py", "--"],
                "adb_serial_env": "MY_ADB_SERIAL",
                "interval_seconds": 0.25,
            },
        )

        raw = base_config()
        raw["phone_sampling"] = {"enabled": True}
        normalized = bench.validate_config(raw)
        self.assertEqual(
            normalized["phone_sampling"],
            {
                "enabled": True,
                "adb_cmd": ["adb"],
                "adb_serial_env": "PAW_BENCH_ADB_SERIAL",
                "interval_seconds": 5.0,
            },
        )

    def test_invalid_configs_raise_clear_errors(self):
        def mutate(mutator):
            raw = base_config()
            mutator(raw)
            return raw

        cases = [
            ("root_not_object", lambda c: None, "root", None),
            ("unknown_top", lambda c: c.__setitem__("bogus", 1), "unknown top-level", None),
            ("missing_cases", lambda c: c.pop("cases"), "missing required field 'cases'", None),
            ("empty_cases", lambda c: c.__setitem__("cases", []), "non-empty list", None),
            (
                "unknown_case_key",
                lambda c: c["cases"][0].__setitem__("bogus", 1),
                "unknown field",
                None,
            ),
            (
                "missing_name",
                lambda c: c["cases"][0].pop("name"),
                "missing required field 'name'",
                None,
            ),
            (
                "bad_name",
                lambda c: c["cases"][0].__setitem__("name", "../evil"),
                "must match",
                None,
            ),
            (
                "duplicate_name",
                lambda c: c["cases"].append(copy.deepcopy(c["cases"][0])),
                "duplicate case name",
                None,
            ),
            (
                "bad_codec",
                lambda c: c["cases"][0].__setitem__("codec", 3),
                "codec must be 1",
                None,
            ),
            (
                "bad_width",
                lambda c: c["cases"][0].__setitem__("width", 0),
                "width must be an integer >= 1",
                None,
            ),
            (
                "bad_height",
                lambda c: c["cases"][0].__setitem__("height", -2),
                "height must be an integer >= 1",
                None,
            ),
            (
                "bad_fps",
                lambda c: c["cases"][0].__setitem__("fps", 0),
                "fps must be a finite number >= 1",
                None,
            ),
            (
                "nan_fps",
                lambda c: c["cases"][0].__setitem__("fps", float("nan")),
                "fps must be a finite number >= 1",
                None,
            ),
            (
                "bad_audio",
                lambda c: c["cases"][0].__setitem__("audio", 2),
                "audio must be 0 or 1",
                None,
            ),
            (
                "bad_sink",
                lambda c: c["cases"][0].__setitem__("video_sink", "gpu"),
                "video_sink must be one of",
                None,
            ),
            (
                "bad_decoder",
                lambda c: c["cases"][0].__setitem__("decoder", "software"),
                "decoder must be one of",
                None,
            ),
            (
                "bad_video_decoder",
                lambda c: c["cases"][0].__setitem__("video_decoder", "magic"),
                "video_decoder must be one of",
                None,
            ),
            (
                "bad_audio_output",
                lambda c: c["cases"][0].__setitem__("audio_output", ""),
                "audio_output must be a non-empty string",
                None,
            ),
            (
                "missing_factor",
                lambda c: c["cases"][0].pop("codec"),
                "missing required field 'codec'",
                None,
            ),
            (
                "missing_connect",
                lambda c: (
                    c.pop("connect"),
                    c["cases"][0].pop("connect", None),
                ),
                "connect is required",
                None,
            ),
            (
                "bad_connect",
                lambda c: c.__setitem__("connect", "127.0.0.1"),
                "must be 'host:port'",
                None,
            ),
            (
                "bad_connect_port",
                lambda c: c.__setitem__("connect", "127.0.0.1:70000"),
                "port must be in 1..65535",
                None,
            ),
            (
                "bad_repeats",
                lambda c: c.__setitem__("repeats", 0),
                "repeats must be an integer >= 1",
                None,
            ),
            (
                "bad_duration",
                lambda c: c.__setitem__("duration_seconds", 0),
                "duration_seconds must be an integer >= 1",
                None,
            ),
            (
                "both_duration_fields",
                lambda c: c["cases"][0].update({"duration": 5, "duration_seconds": 5}),
                "specify only one of",
                None,
            ),
            (
                "bad_warmup_combo",
                lambda c: c.update({"warmup_runs": 1, "warmup_seconds": 0}),
                "warmup_seconds must be >= 1",
                None,
            ),
            (
                "bad_margin",
                lambda c: c.__setitem__("timeout_margin_seconds", -1),
                "timeout_margin_seconds must be a finite number >= 0",
                None,
            ),
            (
                "passcode_top_level",
                lambda c: c.__setitem__("passcode", "secret"),
                "passcode fields are not allowed",
                None,
            ),
            (
                "passcode_nested_metadata",
                lambda c: c.__setitem__("metadata", {"passcode": "secret"}),
                "passcode fields are not allowed",
                None,
            ),
            (
                "passcode_env",
                lambda c: c["cases"][0].__setitem__("env", {"PAW_PASSCODE": "x"}),
                "passcode fields are not allowed",
                None,
            ),
            (
                "passcode_extra_args",
                lambda c: c["cases"][0].__setitem__(
                    "extra_args", ["--passcode", "secret"]
                ),
                "passcode",
                None,
            ),
            (
                "reserved_extra_arg",
                lambda c: c["cases"][0].__setitem__(
                    "extra_args", ["--dump", "somewhere"]
                ),
                "must not override harness-managed flag",
                None,
            ),
            (
                "reserved_extra_arg_eq",
                lambda c: c["cases"][0].__setitem__(
                    "extra_args", ["--seconds=10"]
                ),
                "must not override harness-managed flag",
                None,
            ),
            (
                "reserved_extra_arg_profile_latency",
                lambda c: c["cases"][0].__setitem__(
                    "extra_args", ["--profile-latency"]
                ),
                "must not override harness-managed flag",
                None,
            ),
            (
                "reserved_extra_arg_profile_latency_eq",
                lambda c: c["cases"][0].__setitem__(
                    "extra_args", ["--profile-latency=1"]
                ),
                "must not override harness-managed flag",
                None,
            ),
            (
                "profile_latency_top_non_bool",
                lambda c: c.__setitem__("profile_latency", "true"),
                "profile_latency must be a boolean",
                None,
            ),
            (
                "profile_latency_case_non_bool",
                lambda c: c["cases"][0].__setitem__("profile_latency", 1),
                "profile_latency must be a boolean",
                None,
            ),
            (
                "env_non_string_value",
                lambda c: c["cases"][0].__setitem__("env", {"PORT": 1234}),
                "must be a string value",
                None,
            ),
            (
                "tags_wrong_type",
                lambda c: c["cases"][0].__setitem__("tags", "tierA"),
                "tags must be a list of strings",
                None,
            ),
            (
                "metadata_wrong_type",
                lambda c: c.__setitem__("metadata", ["x"]),
                "metadata must be a JSON object",
                None,
            ),
            (
                "empty_host_cmd",
                lambda c: c.__setitem__("host_cmd", []),
                "host_cmd must not be empty",
                None,
            ),
            (
                "host_cmd_wrong_type",
                lambda c: c.__setitem__("host_cmd", 42),
                "host_cmd must be a non-empty string",
                None,
            ),
            (
                "phone_sampling_not_object",
                lambda c: c.__setitem__("phone_sampling", []),
                "config.phone_sampling must be a JSON object",
                None,
            ),
            (
                "phone_sampling_unknown_field",
                lambda c: c.__setitem__("phone_sampling", {"bogus": 1}),
                "unknown field",
                None,
            ),
            (
                "phone_sampling_enabled_int",
                lambda c: c.__setitem__("phone_sampling", {"enabled": 1}),
                "enabled must be a boolean",
                None,
            ),
            (
                "phone_sampling_enabled_string",
                lambda c: c.__setitem__("phone_sampling", {"enabled": "true"}),
                "enabled must be a boolean",
                None,
            ),
            (
                "phone_sampling_empty_adb_cmd",
                lambda c: c.__setitem__("phone_sampling", {"adb_cmd": []}),
                "config.phone_sampling.adb_cmd must not be empty",
                None,
            ),
            (
                "phone_sampling_adb_cmd_wrong_type",
                lambda c: c.__setitem__("phone_sampling", {"adb_cmd": 42}),
                "adb_cmd must be a non-empty string",
                None,
            ),
            (
                "phone_sampling_adb_cmd_serial_flag",
                lambda c: c.__setitem__(
                    "phone_sampling", {"adb_cmd": ["adb", "-s", "SERIAL123"]}
                ),
                "must not embed a device serial",
                None,
            ),
            (
                "phone_sampling_adb_serial_key",
                lambda c: c.__setitem__(
                    "phone_sampling", {"adb_serial": "R58M123"}
                ),
                "device serial values are not allowed",
                None,
            ),
            (
                "phone_sampling_serial_key",
                lambda c: c.__setitem__("phone_sampling", {"serial": "R58M123"}),
                "device serial values are not allowed",
                None,
            ),
            (
                "phone_sampling_adb_serial_env_invalid",
                lambda c: c.__setitem__(
                    "phone_sampling", {"adb_serial_env": "1BAD-NAME"}
                ),
                "adb_serial_env must match",
                None,
            ),
            (
                "phone_sampling_adb_serial_env_empty",
                lambda c: c.__setitem__(
                    "phone_sampling", {"adb_serial_env": ""}
                ),
                "adb_serial_env must be a non-empty",
                None,
            ),
            (
                "phone_sampling_interval_too_small",
                lambda c: c.__setitem__(
                    "phone_sampling", {"interval_seconds": 0.05}
                ),
                "interval_seconds must be a finite number >= 0.1",
                None,
            ),
            (
                "phone_sampling_interval_nan",
                lambda c: c.__setitem__(
                    "phone_sampling", {"interval_seconds": float("nan")}
                ),
                "interval_seconds must be a finite number >= 0.1",
                None,
            ),
            (
                "phone_sampling_interval_bool",
                lambda c: c.__setitem__(
                    "phone_sampling", {"interval_seconds": True}
                ),
                "interval_seconds must be a finite number >= 0.1",
                None,
            ),
            (
                "phone_sampling_passcode",
                lambda c: c.__setitem__(
                    "phone_sampling", {"passcode": "secret"}
                ),
                "passcode fields are not allowed",
                None,
            ),
            (
                "host_sampling_not_object",
                lambda c: c.__setitem__("host_sampling", []),
                "config.host_sampling must be a JSON object",
                None,
            ),
            (
                "host_sampling_unknown_field",
                lambda c: c.__setitem__("host_sampling", {"bogus": 1}),
                "unknown field",
                None,
            ),
            (
                "host_sampling_enabled_int",
                lambda c: c.__setitem__("host_sampling", {"enabled": 1}),
                "enabled must be a boolean",
                None,
            ),
            (
                "host_sampling_enabled_string",
                lambda c: c.__setitem__("host_sampling", {"enabled": "true"}),
                "enabled must be a boolean",
                None,
            ),
            (
                "host_sampling_interval_too_small",
                lambda c: c.__setitem__(
                    "host_sampling", {"interval_seconds": 0.05}
                ),
                "interval_seconds must be a finite number >= 0.1",
                None,
            ),
            (
                "host_sampling_interval_nan",
                lambda c: c.__setitem__(
                    "host_sampling", {"interval_seconds": float("nan")}
                ),
                "interval_seconds must be a finite number >= 0.1",
                None,
            ),
            (
                "host_sampling_interval_bool",
                lambda c: c.__setitem__(
                    "host_sampling", {"interval_seconds": True}
                ),
                "interval_seconds must be a finite number >= 0.1",
                None,
            ),
            (
                "host_sampling_interval_string",
                lambda c: c.__setitem__(
                    "host_sampling", {"interval_seconds": "1"}
                ),
                "interval_seconds must be a finite number >= 0.1",
                None,
            ),
            (
                "host_sampling_passcode",
                lambda c: c.__setitem__(
                    "host_sampling", {"passcode": "secret"}
                ),
                "passcode fields are not allowed",
                None,
            ),
        ]

        for label, mutator, expected, _ in cases:
            with self.subTest(label=label):
                raw = mutate(mutator)
                if label == "root_not_object":
                    raw = []
                with self.assertRaises(bench.ConfigError) as context:
                    bench.validate_config(raw)
                self.assertIn(expected, str(context.exception))


class SummaryAndMetricsTests(unittest.TestCase):
    def test_parse_full_summary(self):
        text = "\n".join(
            [
                "--- session summary ---",
                "stop_reason=seconds_elapsed",
                "selected_format=1280x720@30 codec=1 audio_enable=0",
                'peer_name="Alice\'s Phone"',
                "phone_battery_last=87%",
                "rx_frames=42 rx_bytes=123456",
                "rx: video=30 (config=1) audio=5 control=2 unknown=0",
                "tx: frames=4 bytes=40 acks=30 challenge_replies=1",
                "video: processed=31 decoded=27 skipped=2 dropped_acks=1 epochs=0 decode_errors=1",
                "queue: max_bytes=2048 dropped_frames=4 overflow_events=1",
                "video_sink: shm name=phone_as_webcam_nv12_v1 published=24 dropped=3 publish_errors=1 resizes=2",
                "audio: processed=5 decoded=5 samples=4800 bytes=320 dropped=0 decode_errors=0",
                'audio_output: device="CABLE Input (VB-Audio)" format=F32 rate=48000 channels=2 '
                "frames=1024 audio_frames=1024 prefill_frames=0 underruns=1 trimmed_samples=2 "
                "trims=1 queue_pushed=5 queue_dropped=0 stream_errors=0",
                "worker_errors=decode worker stalled; retry",
                r"dump_video=C:\tmp\out\video.h264",
            ]
        )
        parsed = bench.parse_summary(text)
        self.assertEqual(parsed["stop_reason"], "seconds_elapsed")
        self.assertEqual(
            parsed["selected_format"], "1280x720@30 codec=1 audio_enable=0"
        )
        self.assertEqual(parsed["peer_name"], "Alice's Phone")
        self.assertEqual(parsed["phone_battery_last"], 87)
        self.assertEqual(parsed["rx_frames"], 42)
        self.assertEqual(parsed["rx_bytes"], 123456)
        self.assertEqual(parsed["video_rx"], 30)
        self.assertEqual(parsed["video_config_rx"], 1)
        self.assertEqual(parsed["audio_rx"], 5)
        self.assertEqual(parsed["control_rx"], 2)
        self.assertEqual(parsed["unknown_rx"], 0)
        self.assertEqual(parsed["tx_sent_frames"], 4)
        self.assertEqual(parsed["tx_sent_bytes"], 40)
        self.assertEqual(parsed["acks_sent"], 30)
        self.assertEqual(parsed["challenge_replies"], 1)
        self.assertEqual(parsed["video_processed"], 31)
        self.assertEqual(parsed["video_decoded"], 27)
        self.assertEqual(parsed["video_skipped"], 2)
        self.assertEqual(parsed["video_dropped_acks"], 1)
        self.assertEqual(parsed["video_epoch_resets"], 0)
        self.assertEqual(parsed["video_decode_errors"], 1)
        self.assertEqual(parsed["queue_max_bytes"], 2048)
        self.assertEqual(parsed["queue_dropped_frames"], 4)
        self.assertEqual(parsed["queue_overflow_events"], 1)
        self.assertEqual(parsed["video_sink_name"], "phone_as_webcam_nv12_v1")
        self.assertEqual(parsed["video_published"], 24)
        self.assertEqual(parsed["video_dropped_sink"], 3)
        self.assertEqual(parsed["video_publish_errors"], 1)
        self.assertEqual(parsed["video_sink_resizes"], 2)
        self.assertEqual(parsed["audio_processed"], 5)
        self.assertEqual(parsed["audio_decoded"], 5)
        self.assertEqual(parsed["audio_samples"], 4800)
        self.assertEqual(parsed["audio_bytes"], 320)
        self.assertEqual(parsed["audio_dropped"], 0)
        self.assertEqual(parsed["audio_decode_errors"], 0)
        self.assertEqual(parsed["audio_output_device"], "CABLE Input (VB-Audio)")
        self.assertEqual(parsed["audio_output_format"], "F32")
        self.assertEqual(parsed["audio_output_rate"], 48000)
        self.assertEqual(parsed["audio_output_channels"], 2)
        self.assertEqual(parsed["audio_output_frames"], 1024)
        self.assertEqual(parsed["audio_output_audio_frames"], 1024)
        self.assertEqual(parsed["audio_output_prefill_frames"], 0)
        self.assertEqual(parsed["audio_output_underruns"], 1)
        self.assertEqual(parsed["audio_output_trimmed_samples"], 2)
        self.assertEqual(parsed["audio_output_trims"], 1)
        self.assertEqual(parsed["audio_output_queue_pushed"], 5)
        self.assertEqual(parsed["audio_output_queue_dropped"], 0)
        self.assertEqual(parsed["audio_output_stream_errors"], 0)
        self.assertEqual(parsed["worker_errors"], "decode worker stalled; retry")
        self.assertNotIn("dump_video", parsed)
        self.assertFalse(
            any(key.startswith("latency_") for key in parsed), parsed
        )

    def test_parse_partial_summary_and_stream_error(self):
        text = "\n".join(
            [
                "--- session summary ---",
                "stop_reason=peer_closed",
                "rx_frames=1 rx_bytes=10",
                'audio_output: device="Speakers" format=F32 rate=48000 channels=2 '
                "frames=10 audio_frames=10 prefill_frames=0 underruns=0 trimmed_samples=0 "
                "trims=0 queue_pushed=0 queue_dropped=0 stream_errors=1 "
                'stream_error=Some("device lost")',
            ]
        )
        parsed = bench.parse_summary(text)
        self.assertEqual(parsed["stop_reason"], "peer_closed")
        self.assertNotIn("peer_name", parsed)
        self.assertNotIn("video_processed", parsed)
        self.assertEqual(parsed["audio_output_device"], "Speakers")
        self.assertEqual(parsed["audio_output_stream_errors"], 1)
        self.assertEqual(parsed["audio_output_stream_error"], 'Some("device lost")')

        stdout = "noise before summary\n[host] warning\n" + text + "dump_dir=/tmp/run\n"
        block = bench.extract_summary_from_stdout(stdout)
        self.assertIsNotNone(block)
        self.assertTrue(block.startswith("--- session summary ---"))
        self.assertEqual(bench.parse_summary(block)["stop_reason"], "peer_closed")
        self.assertIsNone(bench.extract_summary_from_stdout("no summary here\n"))

    def test_parse_latency_summary_full_and_partial(self):
        lines = ["latency: enabled=1 frames=1798 epochs=2"]
        expected_stage_values = {}
        for index, stage in enumerate(bench.LATENCY_STAGES, 1):
            values = {
                "p50": float(f"{index}.100"),
                "p95": float(f"{index}.200"),
                "p99": float(f"{index}.300"),
                "mean": float(f"{index}.400"),
                "max": float(f"{index}.500"),
            }
            expected_stage_values[stage] = (index, values)
            lines.append(
                f"latency_{stage}: n={index} p50_ms={index}.100 "
                f"p95_ms={index}.200 p99_ms={index}.300 mean_ms={index}.400 "
                f"max_ms={index}.500"
            )
        startup_values = {
            "connect_to_first_rx_ms": 412.5,
            "handshake_to_first_rx_ms": 180.2,
            "connect_to_first_decode_ms": 465.0,
            "handshake_to_first_decode_ms": 232.7,
            "connect_to_first_publish_ms": 478.4,
            "handshake_to_first_publish_ms": 246.1,
        }
        lines.append(
            "latency_startup: "
            + " ".join(
                f"{key}={value:.3f}" for key, value in startup_values.items()
            )
        )
        parsed = bench.parse_summary("\n".join(lines))

        self.assertEqual(parsed["latency_enabled"], 1)
        self.assertIs(type(parsed["latency_enabled"]), int)
        self.assertEqual(parsed["latency_frames"], 1798)
        self.assertIs(type(parsed["latency_frames"]), int)
        self.assertEqual(parsed["latency_epochs"], 2)
        self.assertIs(type(parsed["latency_epochs"]), int)
        for stage, (count, values) in expected_stage_values.items():
            n_key = f"latency_{stage}_n"
            self.assertEqual(parsed[n_key], count, n_key)
            self.assertIs(type(parsed[n_key]), int, n_key)
            for suffix, expected in values.items():
                key = f"latency_{stage}_{suffix}"
                self.assertEqual(parsed[key], expected, key)
                self.assertIs(type(parsed[key]), float, key)
        for suffix, expected in startup_values.items():
            key = f"latency_{suffix}"
            self.assertEqual(parsed[key], expected, key)
            self.assertIs(type(parsed[key]), float, key)

        partial = bench.parse_summary(
            "\n".join(
                [
                    "latency: enabled=1 frames=1 epochs=0",
                    "latency_decode: n=1 p50_ms=4.510 p95_ms=7.210 "
                    "p99_ms=9.880 mean_ms=4.930 max_ms=18.200",
                    "latency_startup: connect_to_first_rx_ms=412.500 "
                    "connect_to_first_decode_ms=465.000",
                ]
            )
        )
        self.assertEqual(partial["latency_decode_n"], 1)
        self.assertIs(type(partial["latency_decode_n"]), int)
        self.assertEqual(partial["latency_decode_p95"], 7.21)
        self.assertIs(type(partial["latency_decode_p95"]), float)
        self.assertEqual(partial["latency_connect_to_first_rx_ms"], 412.5)
        self.assertEqual(partial["latency_connect_to_first_decode_ms"], 465.0)
        for absent in (
            "latency_publish_n",
            "latency_rx_to_publish_p95",
            "latency_sink_wait_p50",
            "latency_connect_to_first_publish_ms",
            "latency_handshake_to_first_publish_ms",
        ):
            self.assertNotIn(absent, partial)

    def test_parse_latency_empty_startup_and_malformed_tokens(self):
        empty_startup = bench.parse_summary(
            "latency: enabled=1 frames=0 epochs=0\nlatency_startup:\n"
        )
        self.assertEqual(empty_startup["latency_enabled"], 1)
        self.assertEqual(empty_startup["latency_frames"], 0)
        self.assertEqual(empty_startup["latency_epochs"], 0)
        self.assertEqual(
            [key for key in empty_startup if key.startswith("latency_")],
            ["latency_enabled", "latency_frames", "latency_epochs"],
        )

        malformed = bench.parse_summary(
            "\n".join(
                [
                    "latency: enabled=maybe frames=3 epochs=1",
                    "latency_decode: n=abc p50_ms=1.500 p95_ms=oops "
                    "p99_ms=nan mean_ms=2.0 max_ms=inf",
                    "latency_startup: connect_to_first_rx_ms=not-a-number",
                ]
            )
        )
        self.assertEqual(malformed["latency_enabled"], "maybe")
        self.assertEqual(malformed["latency_frames"], 3)
        self.assertIs(type(malformed["latency_frames"]), int)
        self.assertEqual(malformed["latency_decode_n"], "abc")
        self.assertEqual(malformed["latency_decode_p50"], 1.5)
        self.assertEqual(malformed["latency_decode_p95"], "oops")
        self.assertEqual(malformed["latency_decode_p99"], "nan")
        self.assertEqual(malformed["latency_decode_mean"], 2.0)
        self.assertEqual(malformed["latency_decode_max"], "inf")
        self.assertEqual(
            malformed["latency_connect_to_first_rx_ms"], "not-a-number"
        )

        old_summary = bench.parse_summary(
            "--- session summary ---\n"
            "stop_reason=seconds_elapsed\n"
            "video: processed=10 decoded=9 skipped=1 dropped_acks=0 "
            "epochs=0 decode_errors=0\n"
        )
        self.assertEqual(old_summary["video_processed"], 10)
        self.assertFalse(
            any(key.startswith("latency_") for key in old_summary),
            old_summary,
        )

    def test_parse_selected_format(self):
        parsed = bench.parse_selected_format(
            "1920x1080@30 codec=2 audio_enable=1"
        )
        self.assertEqual(parsed["selected_width"], 1920)
        self.assertEqual(parsed["selected_height"], 1080)
        self.assertEqual(parsed["selected_fps"], 30)
        self.assertEqual(parsed["selected_codec"], 2)
        self.assertEqual(parsed["selected_audio_enable"], 1)
        parsed_float = bench.parse_selected_format("1280x720@29.97 codec=1 audio_enable=0")
        self.assertEqual(parsed_float["selected_fps"], 29.97)
        self.assertIsNone(bench.parse_selected_format(None)["selected_width"])

    def test_parse_dumpsys_battery_and_adb_command(self):
        text = (
            "Current Battery Service state:\r\n"
            "  AC powered: false\r\n"
            "  USB powered: true\r\n"
            "  Wireless powered: false\r\n"
            "  status: 2\r\n"
            "  present: true\r\n"
            "  level: 87\r\n"
            "  scale: 100\r\n"
            "  voltage: 4123\r\n"
            "  temperature: 320\r\n"
            "  technology: Li-poly\r\n"
        )
        parsed = bench.parse_dumpsys_battery(text)
        self.assertEqual(parsed["level_pct"], 87)
        self.assertEqual(parsed["temperature_c"], 32.0)
        self.assertEqual(parsed["status"], 2)
        self.assertIs(parsed["ac_powered"], False)
        self.assertIs(parsed["usb_powered"], True)
        self.assertIs(parsed["wireless_powered"], False)
        self.assertIs(parsed["present"], True)
        self.assertEqual(parsed["voltage_mv"], 4123)

        partial = bench.parse_dumpsys_battery("  level: 55\r\n  temperature: 365\r\n")
        self.assertEqual(partial["level_pct"], 55)
        self.assertEqual(partial["temperature_c"], 36.5)
        self.assertIsNone(partial["status"])
        self.assertIsNone(partial["ac_powered"])

        empty = bench.parse_dumpsys_battery("")
        self.assertIsNone(empty["level_pct"])
        invalid = bench.parse_dumpsys_battery(
            "level: abc\ntemperature: nope\nvoltage: x\nac powered: maybe\n"
        )
        self.assertIsNone(invalid["level_pct"])
        self.assertIsNone(invalid["temperature_c"])
        self.assertIsNone(invalid["voltage_mv"])
        self.assertIsNone(invalid["ac_powered"])

        self.assertEqual(
            bench.build_adb_command(["adb"], None),
            ["adb", "shell", "dumpsys battery"],
        )
        self.assertEqual(
            bench.build_adb_command(["adb"], "R58M123ABC"),
            ["adb", "-s", "R58M123ABC", "shell", "dumpsys battery"],
        )
        env_name = "PAW_BENCH_TEST_SERIAL_UNIT"
        old = os.environ.pop(env_name, None)
        try:
            self.assertIsNone(bench.resolve_adb_serial(env_name))
            os.environ[env_name] = "  R58M123ABC  "
            self.assertEqual(bench.resolve_adb_serial(env_name), "R58M123ABC")
            os.environ[env_name] = "   "
            self.assertIsNone(bench.resolve_adb_serial(env_name))
        finally:
            if old is None:
                os.environ.pop(env_name, None)
            else:
                os.environ[env_name] = old

    def test_compute_phone_metrics(self):
        samples = [
            {"level_pct": 87, "temperature_c": 32.0, "error": None},
            {"level_pct": 85, "temperature_c": 34.5, "error": None},
            {"level_pct": None, "temperature_c": None, "error": "adb exited with code 1"},
            {"level_pct": 84, "temperature_c": 33.0, "error": None},
            {"level_pct": 84, "temperature_c": 33.0, "error": "adb exited with code 1"},
        ]
        metrics = bench.compute_phone_metrics(samples, 120.0)
        self.assertEqual(metrics["phone_battery_start_pct"], 87)
        self.assertEqual(metrics["phone_battery_end_pct"], 84)
        self.assertEqual(metrics["phone_battery_delta_pct"], -3)
        self.assertEqual(metrics["phone_battery_trend_pct_per_min"], -1.5)
        self.assertEqual(metrics["phone_temp_start_c"], 32.0)
        self.assertEqual(metrics["phone_temp_end_c"], 33.0)
        self.assertEqual(metrics["phone_temp_delta_c"], 1.0)
        self.assertEqual(metrics["phone_temp_max_c"], 34.5)
        self.assertEqual(metrics["phone_sample_count"], 5)
        self.assertEqual(metrics["phone_sampler_error"], "adb exited with code 1")

        short = bench.compute_phone_metrics(samples, 59.9)
        self.assertIsNone(short["phone_battery_trend_pct_per_min"])
        exact_minute = bench.compute_phone_metrics(samples, 60.0)
        self.assertEqual(exact_minute["phone_battery_trend_pct_per_min"], -3.0)

        failed_only = bench.compute_phone_metrics(
            [
                {"level_pct": None, "temperature_c": None, "error": "one"},
                {"level_pct": None, "temperature_c": None, "error": "two"},
            ],
            120.0,
        )
        self.assertIsNone(failed_only["phone_battery_start_pct"])
        self.assertIsNone(failed_only["phone_battery_end_pct"])
        self.assertIsNone(failed_only["phone_battery_delta_pct"])
        self.assertIsNone(failed_only["phone_battery_trend_pct_per_min"])
        self.assertIsNone(failed_only["phone_temp_max_c"])
        self.assertEqual(failed_only["phone_sample_count"], 2)
        self.assertEqual(failed_only["phone_sampler_error"], "one; two")

    def test_computed_metric_math(self):
        fields = {
            "video_processed": 250,
            "video_decoded": 238,
            "video_published": 228,
            "video_skipped": 10,
            "video_dropped_sink": 10,
            "video_decode_errors": 2,
            "rx_bytes": 1_000_000,
        }
        metrics = bench.compute_metrics(fields, 10.0)
        self.assertEqual(metrics["fps_decoded"], 23.8)
        self.assertEqual(metrics["fps_published"], 22.8)
        self.assertEqual(metrics["frame_drop_pct"], 4.0)
        self.assertEqual(metrics["sink_drop_pct"], round(10 / 238 * 100, 4))
        self.assertEqual(metrics["decode_error_pct"], 0.8)
        self.assertEqual(metrics["bitrate_kbps"], 800.0)

        zero_denominator = bench.compute_metrics(
            {
                "video_processed": 0,
                "video_decoded": 0,
                "video_published": 0,
                "video_skipped": 0,
                "video_dropped_sink": 0,
                "video_decode_errors": 0,
                "rx_bytes": 0,
            },
            5.0,
        )
        self.assertEqual(zero_denominator["fps_decoded"], 0.0)
        self.assertEqual(zero_denominator["fps_published"], 0.0)
        self.assertIsNone(zero_denominator["frame_drop_pct"])
        self.assertIsNone(zero_denominator["sink_drop_pct"])
        self.assertIsNone(zero_denominator["decode_error_pct"])
        self.assertEqual(zero_denominator["bitrate_kbps"], 0.0)

        zero_elapsed = bench.compute_metrics(fields, 0.0)
        self.assertIsNone(zero_elapsed["fps_decoded"])
        self.assertIsNone(zero_elapsed["fps_published"])
        self.assertIsNone(zero_elapsed["bitrate_kbps"])

        missing = bench.compute_metrics({}, 10.0)
        self.assertTrue(all(value is None for value in missing.values()))

    def test_sanitize_text(self):
        text = "\n".join(
            [
                "--- session summary ---",
                "stop_reason=seconds_elapsed",
                'peer_name="Alice\'s Phone"',
                "debug: passcode=s3cr3t-value",
                "cmd: host --passcode hunter2",
                'log: connected peer_name="Alice\'s Phone"',
                'noise: hello to Alice\'s Phone',
                '[host] device "[REDACTED]" uid=4F8B77AE487343A5C242AAAC476310C2 category=2',
                'summary: peer_uid=0123456789abcdef0123456789ABCDEF',
            ]
        )
        cleaned = bench.sanitize_text(
            text, include_peer=False, forbidden_values=["Alice's Phone"]
        )
        self.assertNotIn("Alice's Phone", cleaned)
        self.assertNotIn("s3cr3t-value", cleaned)
        self.assertNotIn("hunter2", cleaned)
        self.assertNotIn('peer_name="Alice', cleaned)
        self.assertNotIn("4F8B77AE487343A5C242AAAC476310C2", cleaned)
        self.assertNotIn("0123456789abcdef0123456789ABCDEF", cleaned)
        self.assertIn("passcode=[REDACTED]", cleaned)
        self.assertIn("--passcode [REDACTED]", cleaned)
        self.assertIn("peer_name=[REDACTED]", cleaned)
        self.assertIn("uid=[REDACTED]", cleaned)
        self.assertIn("peer_uid=[REDACTED]", cleaned)

        kept = bench.sanitize_text(text, include_peer=True)
        self.assertIn('peer_name="Alice\'s Phone"', kept)
        self.assertNotIn("s3cr3t-value", kept)
        self.assertNotIn("hunter2", kept)
        self.assertNotIn("4F8B77AE487343A5C242AAAC476310C2", kept)
        self.assertIn("uid=[REDACTED]", kept)

        serial_cleaned = bench.sanitize_text(
            "adb: device 'R58M-SECRET-42' not found",
            include_peer=True,
            sensitive_values=["R58M-SECRET-42"],
        )
        self.assertNotIn("R58M-SECRET-42", serial_cleaned)
        self.assertIn("[REDACTED]", serial_cleaned)


class CliDryRunListTests(unittest.TestCase):
    def _write_config(self, directory: Path, raw: dict) -> Path:
        path = directory / "matrix.json"
        path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
        return path

    def _two_case_config(self) -> dict:
        raw = base_config()
        raw["repeats"] = 2
        raw["timeout_margin_seconds"] = 60
        case_b = copy.deepcopy(raw["cases"][0])
        case_b["name"] = "case_b"
        case_b["connect"] = "192.0.2.10:4699"
        case_b["width"] = 1920
        case_b["height"] = 1080
        case_b["repeats"] = 1
        case_b["duration"] = 2
        case_b["tags"] = ["tierB", "wifi-placeholder"]
        raw["cases"].append(case_b)
        raw["host_cmd"] = ["definitely-not-a-real-bench-command"]
        return raw

    def test_list_outputs_cases_and_counts(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            config_path = self._write_config(tmp_path, self._two_case_config())
            out = tmp_path / "out"
            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                rc = bench.main(
                    ["--config", str(config_path), "--list", "--out", str(out)]
                )
            self.assertEqual(rc, 0)
            self.assertFalse(out.exists())
            output = buffer.getvalue()
            self.assertIn("Planned runs: 5 (warm-up=2, measured=3)", output)
            self.assertIn("case_a", output)
            self.assertIn("case_b", output)
            self.assertIn("total_runs=3", output)
            self.assertIn("total_runs=2", output)
            self.assertIn("127.0.0.1:14699", output)
            self.assertIn("192.0.2.10:4699", output)

    def test_dry_run_prints_commands_without_executing(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            config_path = self._write_config(tmp_path, self._two_case_config())
            out = tmp_path / "out"
            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                rc = bench.main(
                    ["--config", str(config_path), "--dry-run", "--out", str(out)]
                )
            self.assertEqual(rc, 0)
            self.assertFalse(out.exists())
            output = buffer.getvalue()
            self.assertIn("DRY RUN: no host processes will be started.", output)
            self.assertIn("Planned runs: 5 (warm-up=2, measured=3)", output)
            self.assertIn("Phone sampling: disabled", output)
            self.assertIn("Host sampling: disabled", output)
            self.assertIn("case_a", output)
            self.assertIn("case_b", output)
            self.assertEqual(output.count("    cmd: "), 5)
            self.assertEqual(output.count("[warmup-01]"), 2)
            self.assertEqual(output.count("[run-01]"), 2)
            self.assertEqual(output.count("[run-02]"), 1)
            self.assertIn("timeout=61s", output)
            self.assertIn("--connect 127.0.0.1:14699", output)
            self.assertIn("--connect 192.0.2.10:4699", output)
            self.assertIn("--width 1280 --height 720 --fps 30 --codec 1 --audio 0", output)
            self.assertIn("--video-sink none --decoder native --video-decoder auto", output)
            self.assertIn("--audio-output none", output)
            self.assertIn("--dump", output)
            self.assertIn("case_b", output)
            self.assertIn("seconds=2", output)

    def test_profile_latency_preview_in_list_and_dry_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            raw = self._two_case_config()
            raw["warmup_runs"] = 0
            raw["warmup_seconds"] = 0
            raw["profile_latency"] = True
            raw["cases"][0]["profile_latency"] = True
            raw["cases"][1]["profile_latency"] = False
            config_path = self._write_config(tmp_path, raw)
            out = tmp_path / "out"

            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                rc = bench.main(
                    [
                        "--config",
                        str(config_path),
                        "--list",
                        "--out",
                        str(out),
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertFalse(out.exists())
            list_output = buffer.getvalue()
            self.assertIn("profile_latency=true", list_output)
            self.assertIn("profile_latency=false", list_output)

            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                rc = bench.main(
                    [
                        "--config",
                        str(config_path),
                        "--dry-run",
                        "--out",
                        str(out),
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertFalse(out.exists())
            dry_run_output = buffer.getvalue()
            self.assertIn("profile_latency=true", dry_run_output)
            self.assertIn("profile_latency=false", dry_run_output)
            self.assertEqual(dry_run_output.count("--profile-latency"), 2)

    def test_only_and_tag_filters(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            config_path = self._write_config(tmp_path, self._two_case_config())
            out = tmp_path / "out"

            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                rc = bench.main(
                    [
                        "--config",
                        str(config_path),
                        "--list",
                        "--only",
                        "case_a",
                        "--out",
                        str(out),
                    ]
                )
            self.assertEqual(rc, 0)
            output = buffer.getvalue()
            self.assertIn("case_a", output)
            self.assertNotIn("case_b", output)
            self.assertIn("Planned runs: 3 (warm-up=1, measured=2)", output)

            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                rc = bench.main(
                    [
                        "--config",
                        str(config_path),
                        "--list",
                        "--tag",
                        "tierB",
                        "--out",
                        str(out),
                    ]
                )
            self.assertEqual(rc, 0)
            output = buffer.getvalue()
            self.assertIn("case_b", output)
            self.assertNotIn("case_a", output)
            self.assertIn("Planned runs: 2 (warm-up=1, measured=1)", output)

            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr):
                rc = bench.main(
                    [
                        "--config",
                        str(config_path),
                        "--list",
                        "--only",
                        "no_such_case",
                        "--out",
                        str(out),
                    ]
                )
            self.assertEqual(rc, 2)
            self.assertIn("unknown case", stderr.getvalue())

            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                rc = bench.main(
                    [
                        "--config",
                        str(config_path),
                        "--list",
                        "--tag",
                        "no-such-tag",
                        "--out",
                        str(out),
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertIn("No cases match", buffer.getvalue())

    def test_example_matrix_is_valid_and_lists(self):
        example = BENCH_DIR / "matrix.example.json"
        normalized = bench.load_config(example)
        self.assertGreaterEqual(len(normalized["cases"]), 2)
        self.assertLessEqual(len(normalized["cases"]), 3)
        self.assertEqual(
            normalized["phone_sampling"],
            {
                "enabled": False,
                "adb_cmd": ["adb"],
                "adb_serial_env": "PAW_BENCH_ADB_SERIAL",
                "interval_seconds": 5.0,
            },
        )
        self.assertEqual(
            normalized["host_sampling"],
            {"enabled": False, "interval_seconds": 1.0},
        )
        self.assertFalse(normalized["profile_latency"])
        for case in normalized["cases"]:
            self.assertFalse(case["profile_latency"])
        with tempfile.TemporaryDirectory() as tmp:
            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                rc = bench.main(
                    [
                        "--config",
                        str(example),
                        "--list",
                        "--out",
                        str(Path(tmp) / "out"),
                    ]
                )
            self.assertEqual(rc, 0)
            output = buffer.getvalue()
            self.assertIn("Planned runs: 16 (warm-up=3, measured=13)", output)
            self.assertIn("Phone sampling: disabled", output)
            self.assertIn("Host sampling: disabled", output)
            self.assertIn("profile_latency=false", output)
            self.assertIn("tierA_h264_720p30_none", output)
            self.assertIn("tierB_h264_1080p30_shm_wifi", output)


class EndToEndFakeHostTests(unittest.TestCase):
    def _config_with_fake_host(self, fake_host: Path) -> dict:
        raw = base_config()
        raw["host_cmd"] = [sys.executable, str(fake_host)]
        raw["warmup_seconds"] = 1
        raw["warmup_runs"] = 1
        raw["duration_seconds"] = 2
        raw["repeats"] = 2
        raw["timeout_margin_seconds"] = 15
        raw["metadata"] = {
            "device": "test-phone",
            "host": {"os": "test-os"},
            "commit": "abc123",
        }
        return raw

    def test_end_to_end_outputs_and_privacy(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            raw = self._config_with_fake_host(fake_host)
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"

            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                rc = bench.main(
                    ["--config", str(config_path), "--out", str(out)]
                )
            self.assertEqual(rc, 0)

            session_dirs = [path for path in out.iterdir() if path.is_dir()]
            self.assertEqual(len(session_dirs), 1)
            session_dir = session_dirs[0]

            for required in (
                "runs.csv",
                "runs.jsonl",
                "runs.json",
                "metadata.json",
                "summary.md",
            ):
                self.assertTrue((session_dir / required).is_file(), required)

            run_labels = ["warmup-01", "run-01", "run-02"]
            for label in run_labels:
                run_dir = session_dir / "case_a" / label
                self.assertTrue(run_dir.is_dir(), label)
                self.assertTrue((run_dir / "stdout.log").is_file())
                self.assertTrue((run_dir / "stderr.log").is_file())
                self.assertTrue((run_dir / "summary.txt").is_file())
                self.assertFalse((run_dir / "video.h264").exists())
                self.assertFalse((run_dir / "audio_opus.bin").exists())
                self.assertFalse((run_dir / "phone_battery.csv").exists())
                self.assertFalse((run_dir / "host_resources.csv").exists())

                summary_copy = (run_dir / "summary.txt").read_text(encoding="utf-8")
                self.assertIn("--- session summary ---", summary_copy)
                self.assertIn("stop_reason=seconds_elapsed", summary_copy)
                self.assertNotIn("Secret Phone", summary_copy)
                self.assertNotIn("peer_name=", summary_copy)

                stdout_log = (run_dir / "stdout.log").read_text(encoding="utf-8")
                stderr_log = (run_dir / "stderr.log").read_text(encoding="utf-8")
                self.assertIn("fake host starting", stdout_log)
                self.assertNotIn("Secret Phone", stdout_log)
                self.assertNotIn("dummy-secret-value", stdout_log)
                self.assertIn("passcode=[REDACTED]", stdout_log)
                self.assertNotIn("Secret Phone", stderr_log)
                self.assertNotIn("dummy-secret-value", stderr_log)

            rows_json = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            rows_jsonl = read_jsonl(session_dir / "runs.jsonl")
            self.assertEqual(len(rows_json), 3)
            self.assertEqual(rows_json, rows_jsonl)
            self.assertEqual(
                [row["run_label"] for row in rows_json], run_labels
            )
            self.assertEqual([row["warmup"] for row in rows_json], [True, False, False])
            self.assertEqual([row["run_index"] for row in rows_json], [0, 1, 2])
            self.assertEqual([row["run_order"] for row in rows_json], [1, 2, 3])
            self.assertEqual(
                [row["requested_duration_seconds"] for row in rows_json], [1, 2, 2]
            )
            for row in rows_json:
                self.assertEqual(row["status"], "ok")
                self.assertEqual(row["summary_source"], "summary.txt")
                self.assertNotIn("peer_name", row)
                self.assertEqual(row["stop_reason"], "seconds_elapsed")
                self.assertEqual(
                    row["selected_format"], "1280x720@30 codec=1 audio_enable=0"
                )
                self.assertEqual(row["selected_width"], 1280)
                self.assertEqual(row["selected_height"], 720)
                self.assertEqual(row["selected_fps"], 30)
                self.assertEqual(row["selected_codec"], 1)
                self.assertEqual(row["selected_audio_enable"], 0)
                self.assertEqual(row["audio_output_device"], "Fake Output Device")
                self.assertEqual(row["metadata"]["device"], "test-phone")
                self.assertEqual(row["metadata"]["host"]["os"], "test-os")
                self.assertEqual(row["case_metadata"], {})
                self.assertEqual(row["tags"], ["tierA", "h264"])
                self.assertFalse(row["phone_sampling_enabled"])
                for key in bench.PHONE_METRIC_KEYS:
                    self.assertIsNone(row[key], key)
                self.assertFalse(row["host_sampling_enabled"])
                for key in bench.HOST_METRIC_KEYS:
                    self.assertIsNone(row[key], key)
                self.assertNotIn("Secret Phone", json.dumps(row))

            warmup_row = rows_json[0]
            self.assertEqual(warmup_row["video_processed"], 30)
            self.assertEqual(warmup_row["video_decoded"], 27)
            self.assertEqual(warmup_row["video_skipped"], 2)
            self.assertEqual(warmup_row["video_decode_errors"], 1)
            self.assertEqual(warmup_row["video_dropped_sink"], 3)
            self.assertEqual(warmup_row["video_published"], 24)
            self.assertEqual(warmup_row["rx_bytes"], 30 * 1000 + 500)

            measured_row = rows_json[1]
            self.assertEqual(measured_row["video_processed"], 60)
            self.assertEqual(measured_row["video_decoded"], 57)
            self.assertEqual(measured_row["video_skipped"], 2)
            self.assertEqual(measured_row["video_decode_errors"], 1)
            self.assertEqual(measured_row["video_dropped_sink"], 3)
            self.assertEqual(measured_row["video_published"], 54)
            self.assertEqual(measured_row["rx_bytes"], 60 * 1000 + 500)

            elapsed = measured_row["elapsed_seconds"]
            self.assertGreater(elapsed, 0)
            self.assertEqual(
                measured_row["fps_decoded"], round(57 / elapsed, 4)
            )
            self.assertEqual(
                measured_row["fps_published"], round(54 / elapsed, 4)
            )
            self.assertEqual(measured_row["frame_drop_pct"], round(2 / 60 * 100, 4))
            self.assertEqual(
                measured_row["sink_drop_pct"], round(3 / 57 * 100, 4)
            )
            self.assertEqual(
                measured_row["decode_error_pct"], round(1 / 60 * 100, 4)
            )
            self.assertEqual(
                measured_row["bitrate_kbps"],
                round(measured_row["rx_bytes"] * 8 / elapsed / 1000, 4),
            )

            with open(session_dir / "runs.csv", "r", encoding="utf-8", newline="") as handle:
                reader = csv.DictReader(handle)
                csv_rows = list(reader)
                fieldnames = reader.fieldnames or []
            self.assertEqual(len(csv_rows), 3)
            self.assertNotIn("peer_name", fieldnames)
            self.assertIn("meta_device", fieldnames)
            self.assertIn("meta_host_os", fieldnames)
            self.assertIn("audio_output_device", fieldnames)
            for key in ("phone_sampling_enabled", *bench.PHONE_METRIC_KEYS):
                self.assertIn(key, fieldnames)
            for key in ("host_sampling_enabled", *bench.HOST_METRIC_KEYS):
                self.assertIn(key, fieldnames)
            csv_warmup = csv_rows[0]
            csv_measured = csv_rows[1]
            self.assertEqual(csv_warmup["phone_sampling_enabled"], "false")
            self.assertEqual(csv_warmup["phone_battery_start_pct"], "")
            self.assertEqual(csv_warmup["phone_sample_count"], "")
            self.assertEqual(csv_warmup["phone_sampler_error"], "")
            self.assertEqual(csv_warmup["host_sampling_enabled"], "false")
            self.assertEqual(csv_warmup["host_cpu_pct_mean"], "")
            self.assertEqual(csv_warmup["host_cpu_pct_max"], "")
            self.assertEqual(csv_warmup["host_cpu_time_total_s"], "")
            self.assertEqual(csv_warmup["host_rss_mb_mean"], "")
            self.assertEqual(csv_warmup["host_rss_mb_peak"], "")
            self.assertEqual(csv_warmup["host_sample_count"], "")
            self.assertEqual(csv_warmup["host_sampler_warning"], "")
            self.assertEqual(csv_warmup["host_sampler_error"], "")
            self.assertEqual(csv_warmup["run_label"], "warmup-01")
            self.assertEqual(csv_warmup["warmup"], "true")
            self.assertEqual(csv_warmup["run_index"], "0")
            self.assertEqual(csv_measured["run_label"], "run-01")
            self.assertEqual(csv_measured["warmup"], "false")
            self.assertEqual(csv_measured["run_index"], "1")
            self.assertEqual(csv_measured["case_name"], "case_a")
            self.assertEqual(csv_measured["codec"], "1")
            self.assertEqual(csv_measured["width"], "1280")
            self.assertEqual(csv_measured["height"], "720")
            self.assertEqual(csv_measured["fps"], "30")
            self.assertEqual(csv_measured["video_sink"], "none")
            self.assertEqual(csv_measured["tags"], "tierA;h264")
            self.assertEqual(csv_measured["meta_device"], "test-phone")
            self.assertEqual(csv_measured["meta_host_os"], "test-os")
            self.assertEqual(csv_measured["meta_commit"], "abc123")
            self.assertEqual(csv_measured["audio_output_device"], "Fake Output Device")
            self.assertEqual(csv_measured["status"], "ok")
            self.assertAlmostEqual(
                float(csv_measured["fps_decoded"]),
                round(57 / float(csv_measured["elapsed_seconds"]), 4),
                places=4,
            )
            self.assertAlmostEqual(
                float(csv_measured["frame_drop_pct"]),
                round(2 / 60 * 100, 4),
                places=4,
            )
            csv_text = (session_dir / "runs.csv").read_text(encoding="utf-8")
            self.assertNotIn("Secret Phone", csv_text)
            self.assertNotIn("dummy-secret-value", csv_text)

            metadata = json.loads(
                (session_dir / "metadata.json").read_text(encoding="utf-8")
            )
            self.assertEqual(metadata["harness_version"], bench.HARNESS_VERSION)
            self.assertTrue(metadata["started_utc"].endswith("Z"))
            self.assertTrue(metadata["finished_utc"].endswith("Z"))
            self.assertGreaterEqual(metadata["finished_utc"], metadata["started_utc"])
            self.assertIn("system", metadata["platform"])
            self.assertTrue(metadata["python_version"].startswith("3."))
            self.assertIn("git_commit", metadata)
            self.assertIn("git_dirty", metadata)
            self.assertFalse(metadata["include_peer"])
            self.assertFalse(metadata["keep_media"])
            self.assertEqual(
                metadata["phone_sampling"],
                {"enabled": False, "interval_seconds": 5.0},
            )
            self.assertEqual(
                metadata["host_sampling"],
                {"enabled": False, "interval_seconds": 1.0},
            )
            self.assertFalse(metadata["config_snapshot"]["phone_sampling"]["enabled"])
            self.assertFalse(metadata["config_snapshot"]["host_sampling"]["enabled"])
            self.assertEqual(metadata["config_file_name"], "matrix.json")
            self.assertEqual(metadata["filters"], {"only": [], "tags": []})
            self.assertEqual(metadata["config_snapshot"]["cases"][0]["name"], "case_a")
            self.assertEqual(metadata["counts"]["cases"], 1)
            self.assertEqual(metadata["counts"]["total_runs"], 3)
            self.assertEqual(metadata["counts"]["warmup_runs"], 1)
            self.assertEqual(metadata["counts"]["measured_runs"], 2)
            self.assertEqual(metadata["counts"]["by_status"], {"ok": 3})

            summary_md = (session_dir / "summary.md").read_text(encoding="utf-8")
            self.assertIn("# phone-as-webcam benchmark summary", summary_md)
            self.assertIn("case_a", summary_md)
            self.assertIn("ok", summary_md)
            self.assertIn("Measured runs only", summary_md)
            self.assertIn("- Phone sampling: disabled", summary_md)
            self.assertIn("- Host sampling: disabled", summary_md)
            self.assertNotIn("Phone battery/temp", summary_md)
            self.assertNotIn("Host CPU/RAM", summary_md)
            self.assertNotIn("Secret Phone", summary_md)
            self.assertNotIn("peer_name", summary_md)

    def test_profile_latency_end_to_end_rows_csv_summary_and_stdout_fallback(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_runs"] = 1
            raw["warmup_seconds"] = 1
            raw["duration_seconds"] = 2
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 10
            raw["profile_latency"] = True
            stdout_case = copy.deepcopy(raw["cases"][0])
            stdout_case["name"] = "stdout_case"
            stdout_case["warmup_runs"] = 0
            stdout_case["warmup_seconds"] = 0
            stdout_case["env"] = {"FAKE_HOST_STDOUT_ONLY": "1"}
            raw["cases"].append(stdout_case)
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(["--config", str(config_path), "--out", str(out)])
            self.assertEqual(rc, 0)

            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(len(rows), 3)
            self.assertEqual(
                [(row["case_name"], row["run_label"]) for row in rows],
                [
                    ("case_a", "warmup-01"),
                    ("case_a", "run-01"),
                    ("stdout_case", "run-01"),
                ],
            )
            self.assertEqual(
                [row["summary_source"] for row in rows],
                ["summary.txt", "summary.txt", "stdout"],
            )

            startup_expected = {
                "latency_connect_to_first_rx_ms": 412.5,
                "latency_handshake_to_first_rx_ms": 180.2,
                "latency_connect_to_first_decode_ms": 465.0,
                "latency_handshake_to_first_decode_ms": 232.7,
                "latency_connect_to_first_publish_ms": 478.4,
                "latency_handshake_to_first_publish_ms": 246.1,
            }
            for row in rows:
                self.assertIs(row["profile_latency"], True)
                self.assertEqual(row["latency_enabled"], 1)
                self.assertIs(type(row["latency_enabled"]), int)
                self.assertIs(type(row["latency_frames"]), int)
                self.assertIs(type(row["latency_epochs"]), int)
                self.assertEqual(row["latency_epochs"], 1)
                frame_count = int(round(row["requested_duration_seconds"] * 30))
                skipped = 2 if frame_count > 4 else 0
                decode_errors = 1 if frame_count > 4 else 0
                decoded = max(0, frame_count - skipped - decode_errors)
                dropped_sink = min(3, decoded)
                published = decoded - dropped_sink
                self.assertEqual(row["latency_frames"], decoded)
                for stage in bench.LATENCY_STAGES:
                    n_key = f"latency_{stage}_n"
                    expected_n = (
                        published
                        if stage in ("sink_wait", "publish", "rx_to_publish")
                        else decoded
                    )
                    self.assertEqual(row[n_key], expected_n, n_key)
                    self.assertIs(type(row[n_key]), int, n_key)
                    for suffix in ("p50", "p95", "p99", "mean", "max"):
                        key = f"latency_{stage}_{suffix}"
                        self.assertIs(type(row[key]), float, key)
                self.assertEqual(row["latency_decode_n"], decoded)
                self.assertEqual(row["latency_decode_p95"], 7.21)
                self.assertEqual(row["latency_rx_to_publish_p99"], 31.4)
                self.assertEqual(row["latency_sink_wait_n"], published)
                self.assertEqual(row["latency_rx_to_publish_n"], published)
                for key, expected in startup_expected.items():
                    self.assertEqual(row[key], expected, key)
                    self.assertIs(type(row[key]), float, key)

                run_dir = session_dir / row["case_name"] / row["run_label"]
                stdout_log = (run_dir / "stdout.log").read_text(encoding="utf-8")
                self.assertIn("profile_latency=true", stdout_log)
                summary_copy = (run_dir / "summary.txt").read_text(
                    encoding="utf-8"
                )
                self.assertIn("latency_decode:", summary_copy)
                self.assertIn("latency_startup:", summary_copy)

            with open(
                session_dir / "runs.csv", "r", encoding="utf-8", newline=""
            ) as handle:
                reader = csv.DictReader(handle)
                fieldnames = reader.fieldnames or []
                csv_rows = list(reader)
            for key in ("profile_latency", *bench.LATENCY_COLUMNS):
                self.assertIn(key, fieldnames)
            self.assertEqual(len(csv_rows), len(rows))
            for row, csv_row in zip(rows, csv_rows):
                self.assertEqual(csv_row["profile_latency"], "true")
                self.assertEqual(
                    csv_row["latency_enabled"],
                    bench.csv_value(row["latency_enabled"], "latency_enabled"),
                )
                self.assertEqual(
                    csv_row["latency_decode_n"],
                    bench.csv_value(row["latency_decode_n"], "latency_decode_n"),
                )
                self.assertEqual(csv_row["latency_decode_p95"], "7.21")
                self.assertEqual(csv_row["latency_rx_to_publish_p95"], "23.7")
                self.assertEqual(
                    csv_row["latency_connect_to_first_rx_ms"], "412.5"
                )
                for key in bench.LATENCY_COLUMNS:
                    self.assertEqual(
                        csv_row[key],
                        bench.csv_value(row[key], key),
                        (row["case_name"], row["run_label"], key),
                    )

            summary_md = (session_dir / "summary.md").read_text(encoding="utf-8")
            self.assertIn("Host latency p95 ms", summary_md)
            self.assertIn("rx_to_decode=18.400", summary_md)
            self.assertIn("rx_to_publish=23.700", summary_md)
            self.assertIn("not glass-to-glass", summary_md)

            metadata = json.loads(
                (session_dir / "metadata.json").read_text(encoding="utf-8")
            )
            self.assertIs(metadata["profile_latency"], True)
            self.assertIs(metadata["config_snapshot"]["profile_latency"], True)
            self.assertEqual(
                [
                    case["profile_latency"]
                    for case in metadata["config_snapshot"]["cases"]
                ],
                [True, True],
            )

    def test_profile_latency_disabled_override_and_missing_summary_null_columns(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_runs"] = 0
            raw["warmup_seconds"] = 0
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 10
            raw["profile_latency"] = True
            raw["cases"][0]["profile_latency"] = False
            missing_case = copy.deepcopy(raw["cases"][0])
            missing_case["name"] = "missing_case"
            missing_case["profile_latency"] = True
            missing_case["env"] = {"FAKE_HOST_MODE": "no-summary"}
            raw["cases"].append(missing_case)
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(["--config", str(config_path), "--out", str(out)])
            self.assertEqual(rc, 0)

            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(
                [row["case_name"] for row in rows],
                ["case_a", "missing_case"],
            )
            disabled_row, missing_row = rows
            self.assertIs(disabled_row["profile_latency"], False)
            self.assertEqual(disabled_row["status"], "ok")
            self.assertIs(missing_row["profile_latency"], True)
            self.assertEqual(missing_row["status"], "missing_summary")
            for row in rows:
                for key in bench.LATENCY_COLUMNS:
                    self.assertIn(key, row)
                    self.assertIsNone(row[key], key)

            disabled_dir = session_dir / "case_a" / "run-01"
            stdout_log = (disabled_dir / "stdout.log").read_text(
                encoding="utf-8"
            )
            self.assertIn("profile_latency=false", stdout_log)
            disabled_summary = (disabled_dir / "summary.txt").read_text(
                encoding="utf-8"
            )
            self.assertNotIn("latency:", disabled_summary)

            with open(
                session_dir / "runs.csv", "r", encoding="utf-8", newline=""
            ) as handle:
                reader = csv.DictReader(handle)
                fieldnames = reader.fieldnames or []
                csv_rows = list(reader)
            for key in ("profile_latency", *bench.LATENCY_COLUMNS):
                self.assertIn(key, fieldnames)
            self.assertEqual(
                [csv_row["profile_latency"] for csv_row in csv_rows],
                ["false", "true"],
            )
            for csv_row in csv_rows:
                for key in bench.LATENCY_COLUMNS:
                    self.assertEqual(
                        csv_row[key],
                        "",
                        (csv_row["case_name"], key),
                    )

            summary_md = (session_dir / "summary.md").read_text(encoding="utf-8")
            self.assertNotIn("Host latency p95", summary_md)
            self.assertNotIn("Host-side latency metrics", summary_md)

            metadata = json.loads(
                (session_dir / "metadata.json").read_text(encoding="utf-8")
            )
            self.assertIs(metadata["profile_latency"], True)
            self.assertEqual(
                [
                    case["profile_latency"]
                    for case in metadata["config_snapshot"]["cases"]
                ],
                [False, True],
            )

    def test_missing_summary_and_failure_handling(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_runs"] = 0
            raw["warmup_seconds"] = 0
            raw["duration_seconds"] = 1
            raw["timeout_margin_seconds"] = 10
            raw["cases"][0]["name"] = "missing_case"
            raw["cases"][0]["env"] = {"FAKE_HOST_MODE": "no-summary"}
            fail_case = copy.deepcopy(raw["cases"][0])
            fail_case["name"] = "fail_case"
            fail_case["env"] = {"FAKE_HOST_MODE": "fail"}
            raw["cases"].append(fail_case)
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"

            buffer = io.StringIO()
            with contextlib.redirect_stdout(buffer):
                rc = bench.main(["--config", str(config_path), "--out", str(out)])
            self.assertEqual(rc, 0)

            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(len(rows), 2)
            missing_row, failed_row = rows
            self.assertEqual(missing_row["case_name"], "missing_case")
            self.assertEqual(missing_row["status"], "missing_summary")
            self.assertEqual(missing_row["exit_code"], 0)
            self.assertIn("no parseable summary", missing_row["error"])
            self.assertIsNone(missing_row["fps_decoded"])
            self.assertIsNone(missing_row["video_decoded"])
            self.assertIsNone(missing_row["summary_source"])
            self.assertEqual(missing_row["summary_source"], None)

            self.assertEqual(failed_row["case_name"], "fail_case")
            self.assertEqual(failed_row["status"], "failed")
            self.assertEqual(failed_row["exit_code"], 2)
            self.assertIn("host exited with code 2", failed_row["error"])
            self.assertIsNone(failed_row["fps_decoded"])

            metadata = json.loads(
                (session_dir / "metadata.json").read_text(encoding="utf-8")
            )
            self.assertEqual(
                metadata["counts"]["by_status"],
                {"failed": 1, "missing_summary": 1},
            )
            self.assertFalse(
                (session_dir / "missing_case" / "run-01" / "summary.txt").exists()
            )
            stdout_log = (
                session_dir / "missing_case" / "run-01" / "stdout.log"
            ).read_text(encoding="utf-8")
            self.assertNotIn("dummy-secret-value", stdout_log)
            self.assertIn("passcode=[REDACTED]", stdout_log)
            summary_md = (session_dir / "summary.md").read_text(encoding="utf-8")
            self.assertIn("missing_summary=1", summary_md)
            self.assertIn("failed=1", summary_md)

    def test_spawn_failure_is_recorded(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            raw = base_config()
            raw["host_cmd"] = ["definitely-not-a-real-bench-executable-xyz"]
            raw["warmup_runs"] = 0
            raw["warmup_seconds"] = 0
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 5
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(["--config", str(config_path), "--out", str(out)])
            self.assertEqual(rc, 0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(len(rows), 1)
            self.assertEqual(rows[0]["status"], "failed")
            self.assertIn("failed to start host command", rows[0]["error"])
            self.assertIsNone(rows[0]["exit_code"])

    def test_timeout_is_recorded_and_process_is_killed(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_runs"] = 0
            raw["warmup_seconds"] = 0
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 1
            raw["cases"][0]["env"] = {"FAKE_HOST_MODE": "hang"}
            raw["host_sampling"] = {"enabled": True, "interval_seconds": 0.1}
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            started = time.monotonic()
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(["--config", str(config_path), "--out", str(out)])
            wall = time.monotonic() - started
            self.assertEqual(rc, 0)
            self.assertLess(wall, 20.0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(rows[0]["status"], "timeout")
            self.assertIn("timed out", rows[0]["error"])
            self.assertIsNone(rows[0]["fps_decoded"])
            self.assertTrue(rows[0]["host_sampling_enabled"])
            self.assertGreaterEqual(rows[0]["host_sample_count"], 1)
            self.assertIsNone(rows[0]["host_sampler_error"])
            self.assertTrue(
                (session_dir / "case_a" / "run-01" / "host_resources.csv").is_file()
            )
            self.assertEqual(
                [t for t in threading.enumerate() if t.name == "host-sampler"],
                [],
            )

    def test_include_peer_opt_in(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            raw = self._config_with_fake_host(fake_host)
            raw["warmup_runs"] = 0
            raw["warmup_seconds"] = 0
            raw["repeats"] = 1
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(
                    [
                        "--config",
                        str(config_path),
                        "--out",
                        str(out),
                        "--include-peer",
                        "--keep-media",
                    ]
                )
            self.assertEqual(rc, 0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(rows[0]["peer_name"], "Secret Phone")
            run_dir = session_dir / "case_a" / "run-01"
            self.assertTrue((run_dir / "video.h264").is_file())
            self.assertTrue((run_dir / "audio_opus.bin").is_file())
            summary_copy = (run_dir / "summary.txt").read_text(encoding="utf-8")
            self.assertIn('peer_name="Secret Phone"', summary_copy)
            stdout_log = (run_dir / "stdout.log").read_text(encoding="utf-8")
            self.assertIn("Secret Phone", stdout_log)
            self.assertNotIn("dummy-secret-value", stdout_log)
            with open(
                session_dir / "runs.csv", "r", encoding="utf-8", newline=""
            ) as handle:
                reader = csv.DictReader(handle)
                csv_rows = list(reader)
                self.assertIn("peer_name", reader.fieldnames or [])
            self.assertEqual(csv_rows[0]["peer_name"], "Secret Phone")
            metadata = json.loads(
                (session_dir / "metadata.json").read_text(encoding="utf-8")
            )
            self.assertTrue(metadata["include_peer"])
            self.assertTrue(metadata["keep_media"])

    def test_phone_sampling_end_to_end_outputs_and_preservation(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            fake_adb = write_fake_adb(tmp_path, "ok")
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_seconds"] = 1
            raw["warmup_runs"] = 1
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 10
            raw["phone_sampling"] = {
                "enabled": True,
                "adb_cmd": [sys.executable, str(fake_adb)],
                "adb_serial_env": "PAW_BENCH_ADB_SERIAL",
                "interval_seconds": 0.1,
            }
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(
                    ["--config", str(config_path), "--out", str(out)]
                )
            self.assertEqual(rc, 0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(len(rows), 2)
            self.assertEqual([row["warmup"] for row in rows], [True, False])

            for row in rows:
                self.assertEqual(row["status"], "ok")
                self.assertTrue(row["phone_sampling_enabled"])
                run_dir = session_dir / "case_a" / row["run_label"]
                phone_csv = run_dir / "phone_battery.csv"
                self.assertTrue(phone_csv.is_file())
                self.assertFalse((run_dir / "video.h264").exists())
                self.assertFalse((run_dir / "audio_opus.bin").exists())

                with open(phone_csv, "r", encoding="utf-8", newline="") as handle:
                    reader = csv.DictReader(handle)
                    self.assertEqual(
                        reader.fieldnames, bench.PHONE_SAMPLE_CSV_COLUMNS
                    )
                    csv_rows = list(reader)
                self.assertGreaterEqual(len(csv_rows), 2)
                self.assertEqual(row["phone_sample_count"], len(csv_rows))
                for csv_row in csv_rows:
                    self.assertEqual(csv_row["error"], "")
                    self.assertTrue(csv_row["timestamp_utc"].endswith("Z"))
                    self.assertIsNotNone(csv_row["level_pct"])
                    self.assertIsNotNone(csv_row["temperature_c"])
                    self.assertEqual(csv_row["status"], "2")
                    self.assertEqual(csv_row["ac_powered"], "false")
                    self.assertEqual(csv_row["usb_powered"], "true")
                    self.assertEqual(csv_row["wireless_powered"], "false")
                    self.assertEqual(csv_row["voltage_mv"], "4123")

                start_level = int(csv_rows[0]["level_pct"])
                end_level = int(csv_rows[-1]["level_pct"])
                temperatures = [float(item["temperature_c"]) for item in csv_rows]
                start_temp = temperatures[0]
                end_temp = temperatures[-1]
                max_temp = max(temperatures)
                self.assertEqual(row["phone_battery_start_pct"], start_level)
                self.assertEqual(row["phone_battery_end_pct"], end_level)
                self.assertEqual(
                    row["phone_battery_delta_pct"], end_level - start_level
                )
                self.assertIsNone(row["phone_battery_trend_pct_per_min"])
                self.assertEqual(row["phone_temp_start_c"], start_temp)
                self.assertEqual(row["phone_temp_end_c"], end_temp)
                self.assertEqual(
                    row["phone_temp_delta_c"], round(end_temp - start_temp, 4)
                )
                self.assertEqual(row["phone_temp_max_c"], max_temp)
                self.assertIsNone(row["phone_sampler_error"])
                self.assertEqual(row["phone_battery_last"], 87)

            metadata = json.loads(
                (session_dir / "metadata.json").read_text(encoding="utf-8")
            )
            self.assertEqual(
                metadata["phone_sampling"],
                {"enabled": True, "interval_seconds": 0.1},
            )
            self.assertTrue(
                metadata["config_snapshot"]["phone_sampling"]["enabled"]
            )
            summary_md = (session_dir / "summary.md").read_text(encoding="utf-8")
            self.assertIn("- Phone sampling: enabled (interval=0.1s)", summary_md)
            self.assertIn("Phone battery/temp", summary_md)
            self.assertEqual(
                [t for t in threading.enumerate() if t.name == "phone-sampler"],
                [],
            )

    def test_phone_sampling_adb_failure_nonfatal_and_redacts_serial(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            fake_adb = write_fake_adb(tmp_path, "fail")
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_seconds"] = 0
            raw["warmup_runs"] = 0
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 10
            raw["phone_sampling"] = {
                "enabled": True,
                "adb_cmd": [sys.executable, str(fake_adb)],
                "adb_serial_env": "PAW_BENCH_ADB_SERIAL",
                "interval_seconds": 0.1,
            }
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            serial = "R58M-SECRET-SERIAL-42"
            old_serial = os.environ.get("PAW_BENCH_ADB_SERIAL")
            os.environ["PAW_BENCH_ADB_SERIAL"] = serial
            try:
                with contextlib.redirect_stdout(io.StringIO()):
                    rc = bench.main(
                        ["--config", str(config_path), "--out", str(out)]
                    )
            finally:
                if old_serial is None:
                    os.environ.pop("PAW_BENCH_ADB_SERIAL", None)
                else:
                    os.environ["PAW_BENCH_ADB_SERIAL"] = old_serial
            self.assertEqual(rc, 0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(len(rows), 1)
            row = rows[0]
            self.assertEqual(row["status"], "ok")
            self.assertTrue(row["phone_sampling_enabled"])
            for key in (
                "phone_battery_start_pct",
                "phone_battery_end_pct",
                "phone_battery_delta_pct",
                "phone_battery_trend_pct_per_min",
                "phone_temp_start_c",
                "phone_temp_end_c",
                "phone_temp_delta_c",
                "phone_temp_max_c",
            ):
                self.assertIsNone(row[key], key)
            self.assertGreaterEqual(row["phone_sample_count"], 2)
            self.assertIn("adb exited with code 1", row["phone_sampler_error"])
            self.assertIn("[REDACTED]", row["phone_sampler_error"])
            self.assertNotIn(serial, row["phone_sampler_error"])
            self.assertEqual(row["phone_battery_last"], 87)

            run_dir = session_dir / "case_a" / "run-01"
            phone_csv = run_dir / "phone_battery.csv"
            self.assertTrue(phone_csv.is_file())
            self.assertFalse((run_dir / "video.h264").exists())
            with open(phone_csv, "r", encoding="utf-8", newline="") as handle:
                csv_rows = list(csv.DictReader(handle))
            self.assertGreaterEqual(len(csv_rows), 2)
            self.assertEqual(row["phone_sample_count"], len(csv_rows))
            for csv_row in csv_rows:
                self.assertEqual(csv_row["level_pct"], "")
                self.assertEqual(csv_row["temperature_c"], "")
                self.assertIn("adb exited with code 1", csv_row["error"])
                self.assertIn("[REDACTED]", csv_row["error"])
                self.assertNotIn(serial, csv_row["error"])

            for path in (
                session_dir / "runs.json",
                session_dir / "runs.jsonl",
                session_dir / "runs.csv",
                session_dir / "metadata.json",
                session_dir / "summary.md",
                phone_csv,
                run_dir / "stdout.log",
                run_dir / "stderr.log",
                run_dir / "summary.txt",
            ):
                text = path.read_text(encoding="utf-8")
                self.assertNotIn(serial, text, str(path))
            metadata = json.loads(
                (session_dir / "metadata.json").read_text(encoding="utf-8")
            )
            self.assertEqual(
                metadata["phone_sampling"],
                {"enabled": True, "interval_seconds": 0.1},
            )
            self.assertEqual(
                metadata["config_snapshot"]["phone_sampling"]["adb_serial_env"],
                "PAW_BENCH_ADB_SERIAL",
            )

    def test_phone_sampling_missing_adb_is_nonfatal(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_seconds"] = 0
            raw["warmup_runs"] = 0
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 10
            raw["phone_sampling"] = {
                "enabled": True,
                "adb_cmd": ["definitely-not-a-real-adb-command-xyz"],
            }
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(
                    ["--config", str(config_path), "--out", str(out)]
                )
            self.assertEqual(rc, 0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(len(rows), 1)
            row = rows[0]
            self.assertEqual(row["status"], "ok")
            self.assertTrue(row["phone_sampling_enabled"])
            self.assertIsNone(row["phone_battery_start_pct"])
            self.assertIsNone(row["phone_temp_max_c"])
            self.assertGreaterEqual(row["phone_sample_count"], 2)
            self.assertIn("failed to start adb command", row["phone_sampler_error"])
            run_dir = session_dir / "case_a" / "run-01"
            phone_csv = run_dir / "phone_battery.csv"
            self.assertTrue(phone_csv.is_file())
            self.assertFalse((run_dir / "video.h264").exists())
            with open(phone_csv, "r", encoding="utf-8", newline="") as handle:
                csv_rows = list(csv.DictReader(handle))
            self.assertGreaterEqual(len(csv_rows), 2)
            for csv_row in csv_rows:
                self.assertEqual(csv_row["level_pct"], "")
                self.assertIn(
                    "failed to start adb command", csv_row["error"]
                )
            self.assertEqual(
                [t for t in threading.enumerate() if t.name == "phone-sampler"],
                [],
            )

    def test_phone_sampling_interval_elapsed_and_thread_cleanup(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            fake_adb = write_fake_adb(tmp_path, "ok")
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_seconds"] = 0
            raw["warmup_runs"] = 0
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 10
            raw["cases"][0]["env"] = {"FAKE_HOST_SLEEP_SECONDS": "1.2"}
            raw["phone_sampling"] = {
                "enabled": True,
                "adb_cmd": [sys.executable, str(fake_adb)],
                "interval_seconds": 0.1,
            }
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(
                    ["--config", str(config_path), "--out", str(out)]
                )
            self.assertEqual(rc, 0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            row = rows[0]
            elapsed = float(row["elapsed_seconds"])
            self.assertGreater(elapsed, 0.8)
            run_dir = session_dir / "case_a" / "run-01"
            with open(
                run_dir / "phone_battery.csv", "r", encoding="utf-8", newline=""
            ) as handle:
                csv_rows = list(csv.DictReader(handle))
            self.assertGreaterEqual(len(csv_rows), 3)
            self.assertEqual(row["phone_sample_count"], len(csv_rows))
            elapsed_values = [
                float(item["elapsed_seconds"]) for item in csv_rows
            ]
            self.assertEqual(elapsed_values[0], 0.0)
            self.assertEqual(elapsed_values[-1], row["elapsed_seconds"])
            self.assertEqual(elapsed_values, sorted(elapsed_values))
            self.assertTrue(
                any(0.0 < value < elapsed for value in elapsed_values[:-1])
            )
            self.assertEqual(
                [t for t in threading.enumerate() if t.name == "phone-sampler"],
                [],
            )

    def test_host_sampling_end_to_end_outputs_and_preservation(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            fake_adb = write_fake_adb(tmp_path, "ok")
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_runs"] = 0
            raw["warmup_seconds"] = 0
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 10
            raw["cases"][0]["env"] = {
                "FAKE_HOST_BUSY_SECONDS": "0.35",
                "FAKE_HOST_ALLOC_MB": "16",
            }
            raw["phone_sampling"] = {
                "enabled": True,
                "adb_cmd": [sys.executable, str(fake_adb)],
                "adb_serial_env": "PAW_BENCH_ADB_SERIAL",
                "interval_seconds": 5.0,
            }
            raw["host_sampling"] = {"enabled": True, "interval_seconds": 0.1}
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(
                    ["--config", str(config_path), "--out", str(out)]
                )
            self.assertEqual(rc, 0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(len(rows), 1)
            row = rows[0]
            self.assertEqual(row["status"], "ok")
            self.assertTrue(row["phone_sampling_enabled"])
            self.assertTrue(row["host_sampling_enabled"])

            run_dir = session_dir / "case_a" / "run-01"
            self.assertTrue((run_dir / "phone_battery.csv").is_file())
            host_csv = run_dir / "host_resources.csv"
            self.assertTrue(host_csv.is_file())
            self.assertFalse((run_dir / "video.h264").exists())
            self.assertFalse((run_dir / "audio_opus.bin").exists())

            with open(host_csv, "r", encoding="utf-8", newline="") as handle:
                reader = csv.DictReader(handle)
                self.assertEqual(
                    reader.fieldnames, bench.HOST_SAMPLE_CSV_COLUMNS
                )
                host_rows = list(reader)
            self.assertGreaterEqual(len(host_rows), 2)
            self.assertEqual(row["host_sample_count"], len(host_rows))
            for csv_row in host_rows:
                self.assertEqual(csv_row["error"], "")
                self.assertTrue(csv_row["timestamp_utc"].endswith("Z"))
                self.assertGreaterEqual(int(csv_row["process_count"]), 1)
                self.assertGreater(float(csv_row["rss_mb"]), 1.0)
            self.assertEqual(host_rows[0]["cpu_pct"], "")
            self.assertTrue(any(item["cpu_pct"] for item in host_rows[1:]))
            elapsed_values = [
                float(item["elapsed_seconds"]) for item in host_rows
            ]
            self.assertEqual(elapsed_values, sorted(elapsed_values))
            self.assertGreaterEqual(elapsed_values[0], 0.0)

            cpu_pct_values = [
                float(item["cpu_pct"]) for item in host_rows if item["cpu_pct"]
            ]
            rss_values = [float(item["rss_mb"]) for item in host_rows]
            self.assertEqual(
                row["host_cpu_pct_mean"],
                round(statistics.mean(cpu_pct_values), 4),
            )
            self.assertEqual(row["host_cpu_pct_max"], max(cpu_pct_values))
            self.assertGreater(row["host_cpu_pct_max"], 1.0)
            self.assertGreater(row["host_cpu_time_total_s"], 0.0)
            self.assertEqual(
                row["host_rss_mb_mean"],
                round(statistics.mean(rss_values), 4),
            )
            self.assertEqual(row["host_rss_mb_peak"], max(rss_values))
            self.assertIsNone(row["host_sampler_warning"])
            self.assertIsNone(row["host_sampler_error"])

            with open(
                session_dir / "runs.csv", "r", encoding="utf-8", newline=""
            ) as handle:
                reader = csv.DictReader(handle)
                csv_rows = list(reader)
                fieldnames = reader.fieldnames or []
            for key in ("host_sampling_enabled", *bench.HOST_METRIC_KEYS):
                self.assertIn(key, fieldnames)
            csv_row = csv_rows[0]
            self.assertEqual(csv_row["host_sampling_enabled"], "true")
            self.assertEqual(csv_row["host_sample_count"], str(len(host_rows)))
            self.assertEqual(csv_row["host_sampler_warning"], "")
            self.assertEqual(csv_row["host_sampler_error"], "")
            self.assertEqual(
                float(csv_row["host_cpu_pct_max"]), row["host_cpu_pct_max"]
            )
            self.assertEqual(
                float(csv_row["host_rss_mb_peak"]), row["host_rss_mb_peak"]
            )

            metadata = json.loads(
                (session_dir / "metadata.json").read_text(encoding="utf-8")
            )
            self.assertEqual(
                metadata["host_sampling"],
                {"enabled": True, "interval_seconds": 0.1},
            )
            summary_md = (session_dir / "summary.md").read_text(encoding="utf-8")
            self.assertIn("- Host sampling: enabled (interval=0.1s)", summary_md)
            self.assertIn("Phone battery/temp", summary_md)
            self.assertIn("Host CPU/RAM", summary_md)
            self.assertIn("Host metrics", summary_md)
            self.assertEqual(
                [t for t in threading.enumerate() if t.name == "host-sampler"],
                [],
            )

    def test_host_sampling_short_run_is_graceful(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_runs"] = 0
            raw["warmup_seconds"] = 0
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 10
            raw["cases"][0]["env"] = {"FAKE_HOST_SLEEP_SECONDS": "0.25"}
            raw["host_sampling"] = {"enabled": True, "interval_seconds": 5.0}
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            started = time.monotonic()
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(
                    ["--config", str(config_path), "--out", str(out)]
                )
            wall = time.monotonic() - started
            self.assertEqual(rc, 0)
            self.assertLess(wall, 10.0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            row = rows[0]
            self.assertEqual(row["status"], "ok")
            self.assertTrue(row["host_sampling_enabled"])
            self.assertEqual(row["host_sample_count"], 1)
            self.assertIsNone(row["host_cpu_pct_mean"])
            self.assertIsNone(row["host_cpu_pct_max"])
            self.assertIsNone(row["host_cpu_time_total_s"])
            self.assertIsNotNone(row["host_rss_mb_mean"])
            self.assertIsNotNone(row["host_rss_mb_peak"])
            self.assertIsNone(row["host_sampler_error"])
            run_dir = session_dir / "case_a" / "run-01"
            with open(
                run_dir / "host_resources.csv",
                "r",
                encoding="utf-8",
                newline="",
            ) as handle:
                csv_rows = list(csv.DictReader(handle))
            self.assertEqual(len(csv_rows), 1)
            self.assertEqual(csv_rows[0]["cpu_pct"], "")
            self.assertNotEqual(csv_rows[0]["rss_mb"], "")
            self.assertEqual(
                [t for t in threading.enumerate() if t.name == "host-sampler"],
                [],
            )

    def test_host_sampling_spawn_failure_is_handled(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            raw = base_config()
            raw["host_cmd"] = ["definitely-not-a-real-bench-executable-xyz"]
            raw["warmup_runs"] = 0
            raw["warmup_seconds"] = 0
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 5
            raw["host_sampling"] = {"enabled": True, "interval_seconds": 0.5}
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            with contextlib.redirect_stdout(io.StringIO()):
                rc = bench.main(
                    ["--config", str(config_path), "--out", str(out)]
                )
            self.assertEqual(rc, 0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            self.assertEqual(len(rows), 1)
            row = rows[0]
            self.assertEqual(row["status"], "failed")
            self.assertIsNone(row["exit_code"])
            self.assertTrue(row["host_sampling_enabled"])
            self.assertEqual(row["host_sample_count"], 0)
            for key in (
                "host_cpu_pct_mean",
                "host_cpu_pct_max",
                "host_cpu_time_total_s",
                "host_rss_mb_mean",
                "host_rss_mb_peak",
            ):
                self.assertIsNone(row[key], key)
            self.assertIsNone(row["host_sampler_warning"])
            self.assertIn("did not start", row["host_sampler_error"])
            host_csv = (
                session_dir / "case_a" / "run-01" / "host_resources.csv"
            )
            self.assertTrue(host_csv.is_file())
            with open(host_csv, "r", encoding="utf-8", newline="") as handle:
                reader = csv.DictReader(handle)
                self.assertEqual(
                    reader.fieldnames, bench.HOST_SAMPLE_CSV_COLUMNS
                )
                self.assertEqual(list(reader), [])

    def test_host_sampling_warning_error_and_no_passcode_leaks(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            fake_host = write_fake_host(tmp_path)
            raw = base_config()
            raw["host_cmd"] = [sys.executable, str(fake_host)]
            raw["warmup_runs"] = 0
            raw["warmup_seconds"] = 0
            raw["duration_seconds"] = 1
            raw["repeats"] = 1
            raw["timeout_margin_seconds"] = 10
            raw["host_sampling"] = {"enabled": True, "interval_seconds": 0.1}
            config_path = tmp_path / "matrix.json"
            config_path.write_text(json.dumps(raw, indent=2), encoding="utf-8")
            out = tmp_path / "out"
            with mock.patch.object(
                bench,
                "detect_host_wrapper_warning",
                return_value=bench.CARGO_WRAPPER_WARNING,
            ), mock.patch.object(
                bench,
                "create_host_backend",
                side_effect=OSError(
                    "backend unavailable passcode=dummy-secret-value"
                ),
            ):
                with contextlib.redirect_stdout(io.StringIO()):
                    rc = bench.main(
                        ["--config", str(config_path), "--out", str(out)]
                    )
            self.assertEqual(rc, 0)
            session_dir = next(path for path in out.iterdir() if path.is_dir())
            rows = json.loads(
                (session_dir / "runs.json").read_text(encoding="utf-8")
            )
            row = rows[0]
            self.assertEqual(row["status"], "ok")
            self.assertTrue(row["host_sampling_enabled"])
            self.assertEqual(
                row["host_sampler_warning"], bench.CARGO_WRAPPER_WARNING
            )
            self.assertIn("host_cmd launches cargo", row["host_sampler_warning"])
            self.assertIsNone(row["host_cpu_pct_mean"])
            self.assertIsNone(row["host_cpu_pct_max"])
            self.assertIsNone(row["host_cpu_time_total_s"])
            self.assertIsNone(row["host_rss_mb_mean"])
            self.assertIsNone(row["host_rss_mb_peak"])
            self.assertGreaterEqual(row["host_sample_count"], 1)
            self.assertIn("backend unavailable", row["host_sampler_error"])
            self.assertIn("[REDACTED]", row["host_sampler_error"])
            self.assertNotIn("dummy-secret-value", row["host_sampler_error"])

            run_dir = session_dir / "case_a" / "run-01"
            host_csv = run_dir / "host_resources.csv"
            with open(host_csv, "r", encoding="utf-8", newline="") as handle:
                csv_rows = list(csv.DictReader(handle))
            self.assertGreaterEqual(len(csv_rows), 1)
            for csv_row in csv_rows:
                self.assertIn("backend unavailable", csv_row["error"])
                self.assertIn("[REDACTED]", csv_row["error"])
                self.assertNotIn("dummy-secret-value", csv_row["error"])
                self.assertEqual(csv_row["rss_mb"], "")
                self.assertEqual(csv_row["process_count"], "")

            summary_md = (session_dir / "summary.md").read_text(encoding="utf-8")
            self.assertIn("Host sampler warnings: host_cmd launches cargo", summary_md)
            for path in (
                session_dir / "runs.json",
                session_dir / "runs.jsonl",
                session_dir / "runs.csv",
                session_dir / "metadata.json",
                session_dir / "summary.md",
                host_csv,
                run_dir / "stdout.log",
                run_dir / "stderr.log",
                run_dir / "summary.txt",
            ):
                self.assertNotIn(
                    "dummy-secret-value",
                    path.read_text(encoding="utf-8"),
                    str(path),
                )
            self.assertEqual(
                [t for t in threading.enumerate() if t.name == "host-sampler"],
                [],
            )


class PhoneSamplerUnitTests(unittest.TestCase):
    def test_sampler_stop_kills_slow_adb_promptly(self):
        with tempfile.TemporaryDirectory() as tmp:
            fake_adb = write_fake_adb(Path(tmp), "slow")
            sampler = bench.PhoneSampler(
                [sys.executable, str(fake_adb)], None, 0.05
            )
            sampler.start(time.monotonic())
            # Wait until the background thread has actually spawned the slow
            # fake ADB process; process creation can be slow under load and
            # would otherwise make the stop-latency measurement flaky.
            deadline = time.monotonic() + 10.0
            while (
                sampler._active_proc is None
                and time.monotonic() < deadline
            ):
                time.sleep(0.02)
            self.assertIsNotNone(sampler._active_proc)
            started = time.monotonic()
            sampler.stop_and_join(join_timeout=0.1)
            wall = time.monotonic() - started
            self.assertLess(wall, 2.0)
            self.assertEqual(
                [t for t in threading.enumerate() if t.name == "phone-sampler"],
                [],
            )


class HostSamplerUnitTests(unittest.TestCase):
    def test_detect_cargo_wrapper_warning(self):
        self.assertEqual(
            bench.detect_host_wrapper_warning(
                ["cargo", "run", "-p", "phone-as-webcam-host", "--"]
            ),
            bench.CARGO_WRAPPER_WARNING,
        )
        self.assertIn("host_cmd launches cargo", bench.CARGO_WRAPPER_WARNING)
        self.assertIn("prebuilt host binary", bench.CARGO_WRAPPER_WARNING)
        self.assertEqual(
            bench.detect_host_wrapper_warning(
                [r"C:\Users\me\.cargo\bin\cargo.exe", "run"]
            ),
            bench.CARGO_WRAPPER_WARNING,
        )
        self.assertEqual(
            bench.detect_host_wrapper_warning(["/usr/bin/cargo", "run"]),
            bench.CARGO_WRAPPER_WARNING,
        )
        self.assertIsNone(
            bench.detect_host_wrapper_warning(
                [sys.executable, "fake_host.py"]
            )
        )
        self.assertIsNone(bench.detect_host_wrapper_warning([]))

    def test_collect_process_tree(self):
        entries = {1: 0, 2: 1, 3: 1, 4: 2, 5: 99}
        self.assertEqual(bench._collect_process_tree(entries, 1), {1, 2, 3, 4})
        self.assertEqual(bench._collect_process_tree(entries, 2), {2, 4})
        self.assertEqual(bench._collect_process_tree(entries, 99), set())
        self.assertEqual(bench._collect_process_tree(entries, 777), set())

    def test_posix_parse_stat(self):
        line = (
            "1234 (my host (test)) S 42 0 0 0 0 0 0 0 0 0 150 25 0 0 "
            "20 0 1 0 999 100\n"
        )
        self.assertEqual(
            bench._PosixProcessBackend.parse_stat(line), (42, 150, 25)
        )

    def test_compute_host_metrics_math(self):
        samples = [
            {
                "elapsed_seconds": 0.0,
                "cpu_pct": None,
                "rss_mb": 10.0,
                "error": None,
                "cpu_time_s": 1.0,
            },
            {
                "elapsed_seconds": 1.0,
                "cpu_pct": 50.0,
                "rss_mb": 12.0,
                "error": None,
                "cpu_time_s": 1.5,
            },
            {
                "elapsed_seconds": 2.0,
                "cpu_pct": None,
                "rss_mb": None,
                "error": "backend one",
                "cpu_time_s": None,
            },
            {
                "elapsed_seconds": 3.0,
                "cpu_pct": 75.0,
                "rss_mb": 11.0,
                "error": None,
                "cpu_time_s": 2.25,
            },
            {
                "elapsed_seconds": 4.0,
                "cpu_pct": 25.0,
                "rss_mb": 13.0,
                "error": "backend one",
                "cpu_time_s": 2.5,
            },
        ]
        metrics = bench.compute_host_metrics(samples, warning="cargo warn")
        self.assertEqual(metrics["host_cpu_pct_mean"], 50.0)
        self.assertEqual(metrics["host_cpu_pct_max"], 75.0)
        self.assertEqual(metrics["host_cpu_time_total_s"], 1.5)
        self.assertEqual(metrics["host_rss_mb_mean"], 11.5)
        self.assertEqual(metrics["host_rss_mb_peak"], 13.0)
        self.assertEqual(metrics["host_sample_count"], 5)
        self.assertEqual(metrics["host_sampler_warning"], "cargo warn")
        self.assertEqual(metrics["host_sampler_error"], "backend one")

        short = bench.compute_host_metrics(
            [
                {
                    "elapsed_seconds": 0.0,
                    "cpu_pct": None,
                    "rss_mb": 10.0,
                    "error": None,
                    "cpu_time_s": 1.0,
                }
            ]
        )
        self.assertIsNone(short["host_cpu_pct_mean"])
        self.assertIsNone(short["host_cpu_pct_max"])
        self.assertIsNone(short["host_cpu_time_total_s"])
        self.assertEqual(short["host_rss_mb_mean"], 10.0)
        self.assertEqual(short["host_rss_mb_peak"], 10.0)
        self.assertEqual(short["host_sample_count"], 1)
        self.assertIsNone(short["host_sampler_warning"])
        self.assertIsNone(short["host_sampler_error"])

        failed = bench.compute_host_metrics(
            [
                {
                    "elapsed_seconds": 0.0,
                    "cpu_pct": None,
                    "rss_mb": None,
                    "error": "one",
                },
                {
                    "elapsed_seconds": 0.1,
                    "cpu_pct": None,
                    "rss_mb": None,
                    "error": "two",
                },
            ]
        )
        for key in (
            "host_cpu_pct_mean",
            "host_cpu_pct_max",
            "host_cpu_time_total_s",
            "host_rss_mb_mean",
            "host_rss_mb_peak",
        ):
            self.assertIsNone(failed[key], key)
        self.assertEqual(failed["host_sample_count"], 2)
        self.assertEqual(failed["host_sampler_error"], "one; two")

    def test_host_sampler_missing_process_records_error(self):
        sampler = bench.HostSampler(2_000_000_000, 1.0)
        sampler.sample_at(0.0)
        samples = sampler.samples()
        self.assertEqual(len(samples), 1)
        self.assertIsNotNone(samples[0]["error"])
        metrics = bench.compute_host_metrics(samples)
        for key in (
            "host_cpu_pct_mean",
            "host_cpu_pct_max",
            "host_cpu_time_total_s",
            "host_rss_mb_mean",
            "host_rss_mb_peak",
        ):
            self.assertIsNone(metrics[key], key)
        self.assertEqual(metrics["host_sample_count"], 1)
        self.assertIsNotNone(metrics["host_sampler_error"])

    def test_host_sampler_backend_unavailable_and_redacts(self):
        with mock.patch.object(
            bench,
            "create_host_backend",
            side_effect=OSError("backend unavailable passcode=secret-value"),
        ):
            sampler = bench.HostSampler(1234, 0.1)
            sampler.sample_at(0.0)
        samples = sampler.samples()
        self.assertEqual(len(samples), 1)
        self.assertIsNotNone(samples[0]["error"])
        self.assertIn("[REDACTED]", samples[0]["error"])
        self.assertNotIn("secret-value", samples[0]["error"])
        metrics = bench.compute_host_metrics(samples)
        self.assertIsNone(metrics["host_rss_mb_mean"])
        self.assertEqual(metrics["host_sample_count"], 1)
        self.assertIn("[REDACTED]", metrics["host_sampler_error"])
        self.assertNotIn("secret-value", metrics["host_sampler_error"])

    @unittest.skipUnless(
        os.name == "nt" or Path("/proc").is_dir(),
        "host process sampling backend unavailable on this platform",
    )
    def test_host_sampler_real_process_tree(self):
        parent_code = (
            "import subprocess, sys, time\n"
            "child = subprocess.Popen([sys.executable, '-c', "
            "'import time; time.sleep(0.4)'])\n"
            "time.sleep(0.5)\n"
            "child.wait()\n"
        )
        proc = subprocess.Popen(
            [sys.executable, "-c", parent_code],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        sampler = bench.HostSampler(proc.pid, 0.05)
        try:
            sampler.start(time.monotonic())
            proc.wait(timeout=10)
        finally:
            sampler.stop_and_join()
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=5)
        samples = sampler.samples()
        self.assertTrue(samples)
        self.assertTrue(all(sample["error"] is None for sample in samples))
        self.assertTrue(any(float(sample["rss_mb"]) > 0.0 for sample in samples))
        self.assertGreaterEqual(
            max(int(sample["process_count"] or 0) for sample in samples), 2
        )
        metrics = bench.compute_host_metrics(samples)
        self.assertEqual(metrics["host_sample_count"], len(samples))
        self.assertIsNone(metrics["host_sampler_error"])
        self.assertEqual(
            [t for t in threading.enumerate() if t.name == "host-sampler"],
            [],
        )


if __name__ == "__main__":
    unittest.main()
