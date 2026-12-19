#!/usr/bin/env python3
"""Package a built desktop release for GitHub release uploads.

Produces a versioned archive in ``dist/`` containing the built binary/binaries,
``LICENSE`` and ``README.md``. Windows binaries are zipped; Linux/macOS binaries
are packaged in ``.tar.gz`` with executable modes preserved.
"""

from __future__ import annotations

import argparse
import os
import platform
import sys
import tarfile
import zipfile
from pathlib import Path


def arch_tag() -> str:
    machine = platform.machine().lower()
    mapping = {
        "amd64": "x64",
        "x86_64": "x64",
        "x64": "x64",
        "aarch64": "arm64",
        "arm64": "arm64",
        "x86": "x86",
        "i386": "x86",
        "i686": "x86",
    }
    return mapping.get(machine, machine or "unknown")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--os", required=True, choices=["windows", "linux", "macos"])
    parser.add_argument("--version-name", required=True)
    parser.add_argument("--out-dir", default="dist")
    args = parser.parse_args()

    root = Path.cwd()
    target_dir = root / "target" / "release"
    exe_suffix = ".exe" if args.os == "windows" else ""
    binaries = [f"phone-as-webcam{exe_suffix}"]
    if args.os == "windows":
        binaries.append(f"phone-as-webcam-ui{exe_suffix}")

    files: list[tuple[Path, str, int | None]] = []
    for binary in binaries:
        path = target_dir / binary
        if not path.is_file():
            raise SystemExit(f"missing built binary: {path}")
        files.append((path, binary, 0o755 if args.os != "windows" else None))

    for extra in ("LICENSE", "README.md"):
        path = root / extra
        if path.is_file():
            files.append((path, extra, 0o644 if args.os != "windows" else None))

    platform_name = f"{args.os}-{arch_tag()}"
    base_name = f"phone-as-webcam-{args.version_name}-{platform_name}"
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    if args.os == "windows":
        archive = out_dir / f"{base_name}.zip"
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            for path, arcname, _mode in files:
                zf.write(path, arcname)
    else:
        archive = out_dir / f"{base_name}.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            for path, arcname, mode in files:
                info = tar.gettarinfo(str(path), arcname=arcname)
                if mode is not None:
                    info.mode = mode
                with path.open("rb") as handle:
                    tar.addfile(info, handle)

    print(f"Created {archive} ({archive.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
