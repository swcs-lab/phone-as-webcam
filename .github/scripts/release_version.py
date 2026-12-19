#!/usr/bin/env python3
"""Compute and apply the phone-as-webcam release version.

Version scheme requested by the project owner: ``x.xx.xxx`` where

* ``x`` is the major number (incremented on a pull request from ``release``
  into ``stable``),
* ``xx`` is the release/minor number (incremented on a pull request from
  ``main`` into ``release``),
* ``xxx`` is the cumulative commit count in the current release candidate
  (reset by the release baseline, so the next push starts at 1).

Pushes to ``main`` only advance the release-candidate counter (``-rc1``
prerelease marker, no binaries). Merged pull requests from ``main`` to
``release`` produce a release, and merged pull requests from ``release`` to
``stable`` bump the major number while keeping ``xx.xxx`` from the release.

The script intentionally has no third-party dependencies so it runs on every
GitHub-hosted runner with the preinstalled/setup Python.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

PLAIN_TAG_RE = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)$")
RC_TAG_RE = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)-rc\d+$")
WORKSPACE_VERSION_RE = re.compile(
    r'(^\[workspace\.package\]\s*$)(.*?)(?=^\[|\Z)', re.MULTILINE | re.DOTALL
)
CONVENTIONAL_RE = re.compile(
    r"^(?P<type>[A-Za-z]+)(?:\((?P<scope>[^)]+)\))?(?P<breaking>!)?:\s*(?P<desc>.+)$"
)
BASELINE_MARKER_RE = re.compile(r"paw-main-baseline:\s*([0-9a-fA-F]{7,40})")

MODE_LABELS = {
    "main": "Release Candidate",
    "release": "Release",
    "stable": "Stable Release",
}

MODE_DESCRIPTIONS = {
    "main": "Release candidate counter from `main` (no binary artifacts).",
    "release": "Release build created from a merged pull request targeting `release` from `main`.",
    "stable": "Stable release created from a merged pull request targeting `stable` from `release`.",
}

# Conventional Commit type -> (heading, emoji, sort order).
GROUPS = {
    "feat": ("Features", "✨", 10),
    "fix": ("Bug Fixes", "🐛", 20),
    "perf": ("Performance", "⚡", 30),
    "refactor": ("Refactoring", "♻️", 40),
    "docs": ("Documentation", "📝", 50),
    "test": ("Tests", "🧪", 60),
    "tests": ("Tests", "🧪", 60),
    "build": ("Build & Packaging", "📦", 70),
    "ci": ("CI", "🤖", 80),
    "chore": ("Chores", "🧹", 90),
    "style": ("Style", "🎨", 100),
    "revert": ("Reverts", "⏪", 110),
}
OTHER_GROUP = ("Other Changes", "🔧", 999)


def run_git(args: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(
        ["git", *args], text=True, capture_output=True, encoding="utf-8", errors="replace"
    )
    if check and result.returncode != 0:
        raise RuntimeError(
            f"git {' '.join(args)} failed with exit code {result.returncode}: "
            f"{result.stderr.strip()}"
        )
    return result


def git_out(args: list[str], *, check: bool = True) -> str:
    return run_git(args, check=check).stdout.strip()


def resolve_ref(candidates: list[str]) -> str | None:
    for ref in candidates:
        result = run_git(["rev-parse", "--verify", "--quiet", ref], check=False)
        if result.returncode == 0 and result.stdout.strip():
            return ref
    return None


def parse_plain_tag(tag: str) -> tuple[int, int, int] | None:
    match = PLAIN_TAG_RE.match(tag)
    if not match:
        return None
    return tuple(int(part) for part in match.groups())  # type: ignore[return-value]


def parse_any_version(text: str) -> tuple[int, int, int] | None:
    match = re.match(r"^v?(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$", text.strip())
    if not match:
        return None
    return tuple(int(part) for part in match.groups())  # type: ignore[return-value]


def read_cargo_version(root: Path) -> tuple[int, int, int]:
    """Fallback base version when the repository has no release tags yet."""
    cargo = root / "Cargo.toml"
    if cargo.is_file():
        text = cargo.read_text(encoding="utf-8")
        match = WORKSPACE_VERSION_RE.search(text)
        if match:
            block = match.group(2)
            version_match = re.search(r'(?m)^version\s*=\s*"([^"]+)"', block)
            if version_match:
                parsed = parse_any_version(version_match.group(1))
                if parsed:
                    return parsed
    return (0, 1, 0)


def plain_tags() -> list[tuple[str, tuple[int, int, int]]]:
    result = run_git(["tag", "--list"], check=False)
    tags: list[tuple[str, tuple[int, int, int]]] = []
    for name in result.stdout.splitlines():
        name = name.strip()
        parsed = parse_plain_tag(name)
        if parsed is not None:
            tags.append((name, parsed))
    return tags


def latest_plain_tag() -> tuple[str | None, tuple[int, int, int] | None]:
    tags = plain_tags()
    if not tags:
        return None, None
    name, version = max(tags, key=lambda item: item[1])
    return name, version


def commit_count_since(base_commit: str | None, ref: str) -> int:
    if base_commit:
        merge_base = run_git(["merge-base", base_commit, ref], check=False)
        if merge_base.returncode == 0 and merge_base.stdout.strip():
            rev_range = f"{merge_base.stdout.strip()}..{ref}"
        else:
            rev_range = f"{base_commit}..{ref}"
    else:
        rev_range = ref
    output = git_out(["rev-list", "--count", rev_range], check=True)
    return int(output)


def tag_baseline_marker(tag: str | None) -> str | None:
    """Read the main baseline SHA stored in a release/stable tag message."""
    if not tag:
        return None
    result = run_git(
        ["for-each-ref", "--format=%(contents)", f"refs/tags/{tag}"], check=False
    )
    if result.returncode != 0:
        return None
    match = BASELINE_MARKER_RE.search(result.stdout)
    if not match:
        return None
    candidate = match.group(1)
    verify = run_git(["rev-parse", "--verify", "--quiet", f"{candidate}^{{commit}}"], check=False)
    return candidate if verify.returncode == 0 else None


def latest_tag_for_ref(ref: str | None) -> tuple[str | None, tuple[int, int, int] | None]:
    """Latest plain release tag reachable from ref, preferring newest tag date."""
    if ref:
        result = run_git(
            [
                "for-each-ref",
                f"--merged={ref}",
                "--sort=-creatordate",
                "--format=%(refname:short)",
                "refs/tags",
            ],
            check=False,
        )
        for line in result.stdout.splitlines():
            name = line.strip()
            parsed = parse_plain_tag(name)
            if parsed is not None:
                return name, parsed
    return latest_plain_tag()


def previous_plain_tag_before(version: tuple[int, int, int]) -> str | None:
    candidates = [
        (name, parsed)
        for name, parsed in plain_tags()
        if parsed < version
    ]
    if not candidates:
        return None
    return max(candidates, key=lambda item: item[1])[0]


def main_commit_count(base_tag: str | None, base_parent: str | None, ref: str) -> int:
    """Count commits on main since the release baseline.

    Prefer the explicit baseline marker in the latest release/stable tag so
    squash/rebase merges do not disturb the reset. Fall back to the merge-base
    against the latest plain tag, then to all commits.
    """
    baseline = tag_baseline_marker(base_tag)
    if baseline:
        return commit_count_since(baseline, ref)
    if base_parent:
        return commit_count_since(base_parent, ref)
    return commit_count_since(base_tag, ref)


def clean_markdown(text: str) -> str:
    text = text.replace("\r", "").strip()
    text = re.sub(r"\s+", " ", text)
    return text


def collect_commits(
    notes_start: str | None, notes_ref: str
) -> list[tuple[str, str, str]]:
    rev_range = f"{notes_start}..{notes_ref}" if notes_start else notes_ref
    result = run_git(
        [
            "log",
            "--no-merges",
            "--format=%H%x1f%s%x1f%b%x1e",
            rev_range,
        ],
        check=False,
    )
    if result.returncode != 0:
        return []
    commits: list[tuple[str, str, str]] = []
    for record in result.stdout.split("\x1e"):
        record = record.strip("\n")
        if not record.strip():
            continue
        parts = record.split("\x1f", 2)
        if len(parts) < 2:
            continue
        sha = parts[0].strip()
        subject = parts[1].strip()
        body = parts[2].strip() if len(parts) > 2 else ""
        if subject:
            commits.append((sha, subject, body))
    return commits


def first_body_snippet(body: str) -> str:
    lines: list[str] = []
    for line in body.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        if stripped.lower().startswith(
            ("co-authored-by:", "signed-off-by:", "change-id:", "reviewed-by:")
        ):
            continue
        if stripped.startswith("<!--"):
            continue
        lines.append(stripped)
        if len(lines) >= 2:
            break
    snippet = clean_markdown(" ".join(lines))
    if len(snippet) > 260:
        snippet = snippet[:257].rstrip() + "…"
    return snippet


def render_notes(
    *,
    mode: str,
    version: tuple[int, int, int],
    version_name: str,
    tag: str,
    prerelease: bool,
    notes_base: str | None,
    notes_ref: str,
    target_sha: str,
    baseline_marker: str | None,
) -> str:
    commits = collect_commits(notes_base, notes_ref)
    if not commits:
        head_subject = git_out(["log", "-1", "--format=%s"], check=False) or "Maintenance update"
        commits = [(target_sha, head_subject, "")]

    repo = os.environ.get("GITHUB_REPOSITORY", "")
    server = os.environ.get("GITHUB_SERVER_URL", "https://github.com").rstrip("/")
    date = datetime.now(timezone.utc).strftime("%Y-%m-%d")

    lines: list[str] = []
    lines.append(f"# phone-as-webcam {tag}")
    lines.append("")
    lines.append(
        f"**{MODE_LABELS.get(mode, mode)}** · `{version_name}` · {date} · "
        f"{len(commits)} commit(s) since `{notes_base or 'the initial commit'}`"
    )
    lines.append("")
    lines.append(f"> {MODE_DESCRIPTIONS.get(mode, 'Automated release build.')}")
    lines.append("")

    grouped: dict[str, list[tuple[str, str, str, bool, str]]] = {}
    for sha, subject, body in commits:
        parsed = CONVENTIONAL_RE.match(subject)
        commit_type = "other"
        scope = ""
        description = subject
        breaking = False
        if parsed:
            commit_type = parsed.group("type").lower()
            scope = parsed.group("scope") or ""
            description = parsed.group("desc").strip()
            breaking = bool(parsed.group("breaking"))
        title, emoji, _order = GROUPS.get(commit_type, OTHER_GROUP)
        group_key = f"{emoji} {title}"
        grouped.setdefault(group_key, []).append(
            (sha, description, scope, breaking, first_body_snippet(body))
        )

    group_order = {
        f"{emoji} {title}": order
        for _key, (title, emoji, order) in GROUPS.items()
    }
    group_order.setdefault(f"{OTHER_GROUP[1]} {OTHER_GROUP[0]}", OTHER_GROUP[2])

    for group_key in sorted(grouped, key=lambda k: (group_order.get(k, 999), k)):
        lines.append(f"## {group_key}")
        lines.append("")
        for sha, description, scope, breaking, snippet in grouped[group_key]:
            parts: list[str] = []
            if scope:
                parts.append(f"**{scope}:** ")
            parts.append(description)
            if breaking:
                parts.append(" **BREAKING**")
            if repo:
                parts.append(f" — [`{sha[:7]}`]({server}/{repo}/commit/{sha})")
            else:
                parts.append(f" — `{sha[:7]}`")
            lines.append(f"- {''.join(parts)}")
            if snippet:
                lines.append(f"  - _{snippet}_")
        lines.append("")

    if repo and notes_base:
        compare_url = f"{server}/{repo}/compare/{notes_base}...{target_sha}"
        lines.append(f"**Full Changelog**: `{notes_base}...{tag}` ([compare]({compare_url}))")
        lines.append("")
    elif repo:
        lines.append(f"**Repository**: [{repo}]({server}/{repo})")
        lines.append("")

    if baseline_marker:
        # Hidden in rendered Markdown; read by the next run from the annotated tag.
        lines.append(f"<!-- paw-main-baseline: {baseline_marker} -->")
        lines.append("")

    return "\n".join(lines).rstrip() + "\n"


def compute(args: argparse.Namespace) -> dict[str, str]:
    mode = args.mode
    if mode not in MODE_LABELS:
        raise SystemExit(f"unsupported mode: {mode}")

    target_ref = "HEAD"
    target_sha = git_out(["rev-parse", target_ref])

    main_ref = resolve_ref(
        ["refs/remotes/origin/main", "refs/heads/main", "origin/main", "main"]
    )
    main_baseline_ref = main_ref or target_ref

    base_tag, base_version = latest_plain_tag()
    if base_version is None:
        base_version = read_cargo_version(Path.cwd())

    notes_base: str | None = base_tag
    notes_ref = target_ref
    baseline_marker: str | None = None

    if mode == "main":
        major, minor = base_version[0], base_version[1]
        marker = tag_baseline_marker(base_tag)
        commit_count = main_commit_count(base_tag, base_tag, target_ref)
        # If there is no tag, count commits from the branch root.
        if base_tag is None:
            commit_count = commit_count_since(None, target_ref)
        patch = commit_count
        version = (major, minor, patch)
        version_name = f"{major}.{minor}.{patch}-rc1"
        tag = f"v{version_name}"
        prerelease = True
        notes_base = marker or base_tag
        notes_ref = target_ref
        baseline_marker = None
    elif mode == "release":
        major, minor = base_version[0], base_version[1]
        marker = tag_baseline_marker(base_tag)
        commit_count = main_commit_count(base_tag, base_tag, main_baseline_ref)
        if base_tag is None:
            commit_count = commit_count_since(None, main_baseline_ref)
        patch = commit_count
        version = (major, minor + 1, patch)
        version_name = f"{major}.{minor + 1}.{patch}"
        tag = f"v{version_name}"
        prerelease = False
        notes_base = marker or base_tag
        notes_ref = main_baseline_ref
        baseline_marker = git_out(["rev-parse", main_baseline_ref], check=False) or target_sha
    else:  # stable
        release_ref = resolve_ref(
            ["refs/remotes/origin/release", "refs/heads/release", "origin/release", "release"]
        )
        release_tag, release_version = latest_tag_for_ref(release_ref)
        if release_version is None:
            release_version = base_version
            release_tag = base_tag
        major = release_version[0] + 1
        minor = release_version[1]
        patch = release_version[2]
        version = (major, minor, patch)
        version_name = f"{major}.{minor}.{patch}"
        tag = f"v{version_name}"
        prerelease = False
        notes_base = previous_plain_tag_before(release_version)
        notes_ref = release_ref or target_ref
        baseline_marker = tag_baseline_marker(release_tag)
        if not baseline_marker:
            marker_ref = resolve_ref(
                ["refs/remotes/origin/main", "refs/heads/main", "origin/main", "main"]
            )
            baseline_marker = git_out(["rev-parse", marker_ref], check=False) if marker_ref else None

    version_str = f"{version[0]}.{version[1]}.{version[2]}"
    version_code = version[0] * 10_000_000 + version[1] * 10_000 + version[2]
    release_title = f"phone-as-webcam {tag} ({MODE_LABELS[mode]})"

    notes = render_notes(
        mode=mode,
        version=version,
        version_name=version_name,
        tag=tag,
        prerelease=prerelease,
        notes_base=notes_base,
        notes_ref=notes_ref,
        target_sha=target_sha,
        baseline_marker=baseline_marker,
    )

    notes_path = Path(args.notes_file)
    notes_path.parent.mkdir(parents=True, exist_ok=True)
    notes_path.write_text(notes, encoding="utf-8", newline="\n")

    outputs = {
        "mode": mode,
        "version": version_str,
        "version_name": version_name,
        "tag": tag,
        "prerelease": "true" if prerelease else "false",
        "release_title": release_title,
        "version_code": str(version_code),
        "target_sha": target_sha,
        "base_tag": base_tag or "",
        "notes_base": notes_base or "",
        "baseline_marker": baseline_marker or "",
    }
    return outputs


def apply_version(args: argparse.Namespace) -> None:
    version = args.version.strip()
    if not re.match(r"^\d+\.\d+\.\d+(?:-rc\d+)?$", version):
        raise SystemExit(f"invalid version string: {version!r}")
    cargo = Path("Cargo.toml")
    text = cargo.read_text(encoding="utf-8")
    match = WORKSPACE_VERSION_RE.search(text)
    if not match:
        raise SystemExit("Cargo.toml has no [workspace.package] section")
    block = match.group(2)
    new_block, count = re.subn(
        r'(?m)^version\s*=\s*"[^"]+"',
        f'version = "{version}"',
        block,
        count=1,
    )
    if count != 1:
        raise SystemExit("could not find workspace.package version in Cargo.toml")
    updated = text[: match.start(2)] + new_block + text[match.end(2) :]
    cargo.write_text(updated, encoding="utf-8")
    print(f"Applied workspace version {version} to Cargo.toml", file=sys.stderr)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    compute_parser = subparsers.add_parser("compute", help="compute version/tag/notes")
    compute_parser.add_argument(
        "--mode", required=True, choices=sorted(MODE_LABELS), help="branch/pull-request mode"
    )
    compute_parser.add_argument(
        "--notes-file", default="release-notes.md", help="where to write release notes"
    )
    compute_parser.set_defaults(func=compute)

    apply_parser = subparsers.add_parser("apply", help="patch Cargo.toml workspace version")
    apply_parser.add_argument("--version", required=True, help="version to apply")
    apply_parser.set_defaults(func=apply_version)

    args = parser.parse_args()
    result = args.func(args)
    if isinstance(result, dict):
        for key, value in result.items():
            print(f"{key}={value}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
