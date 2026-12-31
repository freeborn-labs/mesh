#!/usr/bin/env python3
"""Run the repository's local pull request readiness checks."""

from __future__ import annotations

import argparse
import re
import shlex
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parent

HARDCODED_PATH_PATTERN = re.compile(
    r"(?:"
    r"/Users/[^/\s\"'`]+"
    r"|/home/[^/\s\"'`]+"
    r"|[A-Za-z]:[\\/]+Users[\\/]+[^\\/\s\"'`]+"
    r"|/nix/store/"
    r"|/private/var/folders/"
    r")"
)
SKIP_PATH_PARTS = frozenset({".git", "target", "node_modules", "dist", "build", "__pycache__"})
SKIP_FILENAMES = frozenset({"Cargo.lock", "package-lock.json", "pr_ready.py"})
ALLOW_PATH_MARKER = "pr-ready: allow-path"


def iter_repo_files() -> list[Path]:
    result = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=ROOT,
        check=False,
        capture_output=True,
    )
    if result.returncode != 0:
        raise RuntimeError(result.stderr.decode("utf-8", "replace").strip() or "git ls-files failed")
    files: list[Path] = []
    for raw in result.stdout.split(b"\0"):
        if not raw:
            continue
        rel = Path(raw.decode("utf-8", "surrogateescape"))
        if rel.name in SKIP_FILENAMES:
            continue
        if any(part in SKIP_PATH_PARTS for part in rel.parts):
            continue
        full = ROOT / rel
        if full.is_file():
            files.append(full)
    return files


def check_hardcoded_paths() -> bool:
    print("\n[hardcoded paths] scanning repository files", flush=True)
    findings: list[str] = []
    for path in iter_repo_files():
        try:
            data = path.read_bytes()
        except OSError as error:
            print(f"[WARN] skipping unreadable file {path.relative_to(ROOT)}: {error}")
            continue
        if b"\0" in data[:8192]:
            continue
        text = data.decode("utf-8", errors="ignore")
        for lineno, line in enumerate(text.splitlines(), start=1):
            if ALLOW_PATH_MARKER in line:
                continue
            match = HARDCODED_PATH_PATTERN.search(line)
            if match:
                rel = path.relative_to(ROOT)
                findings.append(f"  {rel}:{lineno}: {match.group(0)}")
    if findings:
        print(f"[FAIL] hardcoded paths ({len(findings)} finding(s)):")
        for line in findings[:50]:
            print(line)
        if len(findings) > 50:
            print(f"  ... and {len(findings) - 50} more")
        print(f"Use relative/env-based paths, or annotate intentional examples with '{ALLOW_PATH_MARKER}'.")
        return False
    print("[PASS] hardcoded paths")
    return True


def run_check(label: str, command: list[str]) -> bool:
    print(f"\n[{label}] {shlex.join(command)}", flush=True)
    result = subprocess.run(command, cwd=ROOT, check=False)
    status = "PASS" if result.returncode == 0 else f"FAIL (exit {result.returncode})"
    print(f"[{status}] {label}", flush=True)
    return result.returncode == 0


def git_output(*args: str) -> str:
    result = subprocess.run(
        ["git", *args], cwd=ROOT, check=False, text=True, capture_output=True
    )
    if result.returncode:
        raise RuntimeError(result.stderr.strip() or f"git {' '.join(args)} failed")
    return result.stdout.strip()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--ci",
        action="store_true",
        help="run build checks for CI without requiring a clean tracked branch",
    )
    parser.add_argument(
        "--allow-dirty",
        action="store_true",
        help="run build checks even when the worktree has local changes",
    )
    parser.add_argument(
        "--paths-only",
        action="store_true",
        help="run only the hardcoded local path scan",
    )
    args = parser.parse_args()

    if args.paths_only:
        return 0 if check_hardcoded_paths() else 1

    failures = 0
    mode = "CI" if args.ci else "local"
    print(f"Freeborn PR readiness checks ({mode}; read-only; does not push or merge)")

    if not check_hardcoded_paths():
        failures += 1

    if args.ci:
        print("[SKIP] branch/upstream and clean-worktree checks are local-only")
    else:
        try:
            branch = git_output("branch", "--show-current")
            upstream = git_output("rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}")
            ahead_behind = git_output(
                "rev-list", "--left-right", "--count", f"{upstream}...HEAD"
            )
            behind, ahead = (int(part) for part in ahead_behind.split())
            print(f"[PASS] branch={branch}, upstream={upstream}, behind={behind}, ahead={ahead}")
            if ahead or behind:
                print("[FAIL] branch and upstream differ; synchronize before requesting review")
                failures += 1
        except (RuntimeError, ValueError) as error:
            print(f"[FAIL] branch/upstream status: {error}")
            failures += 1

        try:
            changes = git_output("status", "--porcelain")
            if changes and not args.allow_dirty:
                print("[FAIL] worktree is not clean (use --allow-dirty to run checks anyway)")
                print(changes)
                failures += 1
            elif changes:
                print("[WARN] worktree has changes; continuing because --allow-dirty was set")
            else:
                print("[PASS] worktree is clean")
        except RuntimeError as error:
            print(f"[FAIL] worktree status: {error}")
            failures += 1

    cargo_mode = [] if args.ci else ["--offline"]
    checks = [
        ("format", ["cargo", "fmt", "--all", "--", "--check"]),
        ("workspace check", ["cargo", "check", "--workspace", "--locked", *cargo_mode]),
        ("workspace tests", ["cargo", "test", "--workspace", "--locked", *cargo_mode]),
        (
            "strict clippy",
            ["cargo", "clippy", "--workspace", "--locked", *cargo_mode, "--", "-D", "warnings"],
        ),
        (
            "rustdoc",
            [
                "env",
                "RUSTDOCFLAGS=-D warnings",
                "cargo",
                "doc",
                "--workspace",
                "--no-deps",
                "--locked",
                *cargo_mode,
            ],
        ),
    ]
    for label, command in checks:
        if not run_check(label, command):
            failures += 1

    if failures:
        print(f"\nPR readiness: FAIL ({failures} check(s) need attention)")
        return 1
    print("\nPR readiness: PASS")
    return 0


if __name__ == "__main__":
    sys.exit(main())
