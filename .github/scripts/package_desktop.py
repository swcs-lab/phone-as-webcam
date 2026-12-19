#!/usr/bin/env python3
"""Package a built desktop release for GitHub release uploads.

Windows releases ship a single versioned GUI executable (no CLI binary and no
zip archive). Linux/macOS releases ship the host CLI in a ``.tar.gz`` archive
together with ``LICENSE`` and ``README.md``.
"""

from __future__ import annotations

import argparse
import platform
import shutil
import tarfile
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
    platform_name = f"{args.os}-{arch_tag()}"
    base_name = f"phone-as-webcam-{args.version_name}-{platform_name}"
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    if args.os == "windows":
        binary = target_dir / "phone-as-webcam-ui.exe"
        if not binary.is_file():
            raise SystemExit(f"missing built binary: {binary}")
        exe = out_dir / f"{base_name}.exe"
        shutil.copy2(binary, exe)
        print(f"Created {exe} ({exe.stat().st_size} bytes)")
        return 0

    files: list[tuple[Path, str, int]] = []
    host = target_dir / "phone-as-webcam"
    if not host.is_file():
        raise SystemExit(f"missing built binary: {host}")
    files.append((host, "phone-as-webcam", 0o755))

    for extra in ("LICENSE", "README.md"):
        path = root / extra
        if path.is_file():
            files.append((path, extra, 0o644))

    archive = out_dir / f"{base_name}.tar.gz"
    with tarfile.open(archive, "w:gz") as tar:
        for path, arcname, mode in files:
            info = tar.gettarinfo(str(path), arcname=arcname)
            info.mode = mode
            with path.open("rb") as handle:
                tar.addfile(info, handle)

    print(f"Created {archive} ({archive.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
