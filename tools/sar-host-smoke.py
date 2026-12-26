#!/usr/bin/env python3
"""Automated clean-room SAR host smoke test (FR-005A.12/.13).

Requires Windows with the Microsoft-signed Synchronous Audio Router v0.14.0+
installed, Rust/Cargo and ffmpeg on PATH. Builds and runs the `sar_tone`
example, captures every created endpoint concurrently through DirectShow
(ffmpeg), analyzes frequency/level/continuity, and checks endpoint cleanup after
the host exits.

Usage:
    python tools/sar-host-smoke.py [--endpoints 2] [--capture-seconds 3]
"""

import argparse
import math
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import wave

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
EXPECTED_FREQS = [440.0, 880.0, 1320.0, 1760.0]


def list_audio_devices():
    """Return {friendly_name: alternative_name} for DirectShow audio devices."""
    result = subprocess.run(
        ["ffmpeg", "-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=20,
    )
    lines = result.stdout.splitlines()
    devices = {}
    name_re = re.compile(r'"([^"]+)" \(audio\)')
    alt_re = re.compile(r'Alternative name "([^"]+)"')
    current = None
    for line in lines:
        m = name_re.search(line)
        if m:
            current = m.group(1)
            continue
        a = alt_re.search(line)
        if a and current:
            devices[current] = a.group(1)
            current = None
    return devices


def capture_device(alt_name, out_path, seconds):
    args = [
        "ffmpeg",
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "dshow",
        "-i",
        f"audio={alt_name}",
        "-t",
        str(seconds),
        "-ac",
        "1",
        "-ar",
        "48000",
        "-c:a",
        "pcm_s16le",
        out_path,
    ]
    return subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)


def analyze_wave(path, expected_hz):
    with wave.open(path, "rb") as w:
        rate = w.getframerate()
        channels = w.getnchannels()
        frames = w.getnframes()
        raw = w.readframes(frames)
    samples = struct.unpack("<%dh" % (len(raw) // 2), raw)
    if not samples or rate == 0 or channels != 1:
        raise SystemExit(f"FAIL: {path}: empty or non-mono capture")

    window = rate // 10  # 100 ms
    rms_values = []
    for start in range(0, len(samples) - window + 1, window):
        chunk = samples[start : start + window]
        rms = math.sqrt(sum(x * x for x in chunk) / window)
        rms_values.append(rms)
    if not rms_values:
        raise SystemExit(f"FAIL: {path}: too short to analyze")
    near_silent = sum(1 for r in rms_values if r < 50.0)
    peak = max(abs(x) for x in samples)
    if peak < 1000:
        raise SystemExit(f"FAIL: {path}: peak {peak} too low (no audio?)")
    if near_silent > 0:
        raise SystemExit(f"FAIL: {path}: {near_silent} near-silent 100 ms windows")
    min_rms, max_rms = min(rms_values), max(rms_values)
    if min_rms < max_rms * 0.5:
        raise SystemExit(
            f"FAIL: {path}: RMS swing too large ({min_rms:.1f}..{max_rms:.1f}) - dropouts?"
        )

    mid = samples[len(samples) // 4 : len(samples) // 4 + min(rate, len(samples) // 2)]
    crossings = sum(1 for i in range(1, len(mid)) if mid[i - 1] <= 0 < mid[i])
    duration_mid = len(mid) / rate
    measured_hz = crossings / duration_mid if duration_mid > 0 else 0.0
    tolerance = max(8.0, expected_hz * 0.03)
    if abs(measured_hz - expected_hz) > tolerance:
        raise SystemExit(
            f"FAIL: {path}: measured {measured_hz:.1f} Hz, expected {expected_hz:.1f} Hz"
        )
    return {
        "frames": frames,
        "seconds": frames / rate,
        "hz": measured_hz,
        "peak": peak,
        "rms_min": min_rms,
        "rms_max": max_rms,
        "near_silent_windows": near_silent,
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--endpoints", type=int, default=2)
    parser.add_argument("--capture-seconds", type=int, default=3)
    args = parser.parse_args()
    if not (1 <= args.endpoints <= 4):
        parser.error("--endpoints must be 1..4")
    if shutil.which("ffmpeg") is None:
        print("FAIL: ffmpeg not found on PATH")
        return 2
    if sys.platform != "win32":
        print("SKIP: SAR host is Windows-only")
        return 0

    build = subprocess.run(
        ["cargo", "build", "-q", "-p", "phone-as-webcam-sinks", "--example", "sar_tone"],
        cwd=REPO_ROOT,
        check=False,
    )
    if build.returncode != 0:
        print("FAIL: cargo build failed")
        return build.returncode or 1
    exe = os.path.join(
        REPO_ROOT, "target", "debug", "examples", "sar_tone.exe" if os.name == "nt" else "sar_tone"
    )
    if not os.path.exists(exe):
        print(f"FAIL: example binary missing: {exe}")
        return 1

    total_seconds = args.capture_seconds + 12
    proc = subprocess.Popen(
        [exe, str(total_seconds), str(args.endpoints)],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    output_lines = []

    def read_lines():
        assert proc.stdout is not None
        for line in proc.stdout:
            output_lines.append(line.rstrip())
        return

    # Wait for READY while draining stdout in a background thread.
    import threading

    reader = threading.Thread(target=read_lines, daemon=True)
    reader.start()
    deadline = time.time() + 15
    while time.time() < deadline:
        if any("READY" in line for line in output_lines):
            break
        if proc.poll() is not None:
            print("\n".join(output_lines))
            print("FAIL: sar_tone exited before READY")
            return 1
        time.sleep(0.1)
    else:
        proc.terminate()
        print("\n".join(output_lines))
        print("FAIL: sar_tone did not become READY")
        return 1

    expected_names = [
        f"P.A.W: SAR Test {chr(ord('A') + i)} (Synchronous Audio Router)"
        for i in range(args.endpoints)
    ]
    alt_by_name = {}
    deadline = time.time() + 12
    while time.time() < deadline:
        devices = list_audio_devices()
        alt_by_name = {n: devices[n] for n in expected_names if n in devices}
        if len(alt_by_name) == len(expected_names):
            break
        time.sleep(0.5)
    if len(alt_by_name) != len(expected_names):
        print("Visible devices:", sorted(list_audio_devices()))
        proc.terminate()
        print("\n".join(output_lines))
        print("FAIL: not all SAR endpoints enumerated by Windows")
        return 1

    tmpdir = tempfile.mkdtemp(prefix="paw-sar-smoke-")
    captures = []
    try:
        for index, name in enumerate(expected_names):
            out = os.path.join(tmpdir, f"cap{chr(ord('A') + index)}.wav")
            p = capture_device(alt_by_name[name], out, args.capture_seconds)
            captures.append((index, name, out, p))
        failed = False
        for index, name, out, p in captures:
            _, stderr = p.communicate(timeout=args.capture_seconds + 20)
            if p.returncode != 0:
                print(f"FAIL: capture {name} exited {p.returncode}: {stderr!r}")
                failed = True
                continue
            info = analyze_wave(out, EXPECTED_FREQS[index])
            print(
                f"PASS capture {name}: {info['seconds']:.2f}s, "
                f"{info['hz']:.1f} Hz, peak={info['peak']}, "
                f"rms={info['rms_min']:.0f}..{info['rms_max']:.0f}, "
                f"silent_windows={info['near_silent_windows']}"
            )
        if failed:
            proc.terminate()
            return 1
    finally:
        for _, _, _, p in captures:
            if p.poll() is None:
                p.terminate()
        shutil.rmtree(tmpdir, ignore_errors=True)

    # Wait for graceful host exit and endpoint withdrawal.
    try:
        proc.wait(timeout=total_seconds + 15)
    except subprocess.TimeoutExpired:
        proc.terminate()
        print("FAIL: sar_tone did not exit")
        return 1
    reader.join(timeout=2)
    if proc.returncode != 0:
        print("\n".join(output_lines))
        print(f"FAIL: sar_tone exited {proc.returncode}")
        return 1
    if not any("DONE" in line for line in output_lines):
        print("\n".join(output_lines))
        print("FAIL: missing DONE marker")
        return 1
    deadline = time.time() + 5
    while time.time() < deadline:
        remaining = [n for n in list_audio_devices() if n in expected_names]
        if not remaining:
            break
        time.sleep(0.25)
    if remaining:
        print(f"FAIL: endpoints still visible after host exit: {remaining}")
        return 1
    print(f"PASS: {args.endpoints} endpoint(s) captured and cleaned up")
    return 0


if __name__ == "__main__":
    sys.exit(main())
