#!/usr/bin/env python3
"""Run the repository's local pull request readiness checks."""

from __future__ import annotations

import argparse
import shlex
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parent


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
        "--allow-dirty",
        action="store_true",
        help="run build checks even when the worktree has local changes",
    )
    args = parser.parse_args()

    failures = 0
    print("Freeborn PR readiness checks (read-only; does not push or merge)")

    try:
        branch = git_output("branch", "--show-current")
        upstream = git_output("rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}")
        ahead_behind = git_output("rev-list", "--left-right", "--count", f"{upstream}...HEAD")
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

    checks = [
        ("format", ["cargo", "fmt", "--all", "--", "--check"]),
        ("workspace check", ["cargo", "check", "--workspace", "--locked", "--offline"]),
        ("workspace tests", ["cargo", "test", "--workspace", "--locked", "--offline"]),
        (
            "strict clippy",
            ["cargo", "clippy", "--workspace", "--locked", "--offline", "--", "-D", "warnings"],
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
                "--offline",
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
