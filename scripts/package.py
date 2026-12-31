#!/usr/bin/env python3
"""Deterministic packaging CLI for Freeborn Mesh (Stage 1).

Reads targets from ``packaging/release.toml`` and supports ``--list``,
``--target <id>``, and ``--dry-run``. Leaves root CI scripts untouched.
"""

from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent
LIB_DIR = SCRIPT_DIR / "lib"
if str(LIB_DIR) not in sys.path:
    sys.path.insert(0, str(LIB_DIR))

from build_utils import (  # noqa: E402
    TomlUnavailableError,
    build_deterministic_targz,
    load_toml,
    write_sha256sums,
)

PACKAGEABLE_STATUSES = {"implemented", "experimental"}


def _resolve_source_epoch(manifest: dict[str, Any], cli_epoch: int | None) -> int:
    if cli_epoch is not None:
        return cli_epoch
    env_epoch = os.environ.get("SOURCE_DATE_EPOCH")
    if env_epoch is not None:
        return int(env_epoch)
    project = manifest.get("project", {})
    return int(project.get("source_epoch", 0))


def _list_targets(manifest: dict[str, Any]) -> int:
    targets: dict[str, Any] = manifest.get("targets", {})
    if not targets:
        print("No targets defined in manifest.")
        return 0

    project = manifest.get("project", {})
    print(
        f"{project.get('name', 'freeborn-mesh')} "
        f"v{project.get('version', '0.0.0')} "
        f"({project.get('license', 'unknown')})"
    )
    print()
    print(f"{'TARGET':<22} {'STATUS':<14} {'FORMAT':<12} {'DESCRIPTION'}")
    print(f"{'-' * 22} {'-' * 14} {'-' * 12} {'-' * 40}")
    for target_id, spec in targets.items():
        status = str(spec.get("status", "unknown"))
        fmt = str(spec.get("format", "-"))
        desc = str(spec.get("description", ""))
        print(f"{target_id:<22} {status:<14} {fmt:<12} {desc}")
    return 0


def _collect_entries(
    target_id: str,
    spec: dict[str, Any],
    repo_root: Path,
    bin_dir: Path | None,
) -> tuple[list[tuple[Path, str]], list[str]]:
    entries: list[tuple[Path, str]] = []
    missing: list[str] = []

    for binary in spec.get("binaries", []):
        if bin_dir is not None:
            src = bin_dir / binary
        else:
            rust_target = spec.get("rust_target")
            if rust_target:
                src = repo_root / "target" / rust_target / "release" / binary
            else:
                src = repo_root / "target" / "release" / binary
        arcname = f"{target_id}/bin/{binary}"
        if src.is_file():
            entries.append((src, arcname))
        else:
            missing.append(str(src))

    for rel_path in spec.get("extra_files", []):
        src = repo_root / rel_path
        arcname = f"{target_id}/{Path(rel_path).name}"
        if src.is_file():
            entries.append((src, arcname))
        else:
            missing.append(str(src))

    return entries, missing


def _package_target(
    manifest: dict[str, Any],
    target_id: str,
    out_dir: Path,
    bin_dir: Path | None,
    dry_run: bool,
    source_epoch: int,
) -> int:
    targets: dict[str, Any] = manifest.get("targets", {})
    if target_id not in targets:
        print(
            f"error: unknown target '{target_id}'. Run with --list to see available targets.",
            file=sys.stderr,
        )
        return 2

    spec = targets[target_id]
    status = str(spec.get("status", "unknown"))
    fmt = str(spec.get("format", "tar.gz"))
    project = manifest.get("project", {})
    version = str(project.get("version", "0.1.0"))
    name = str(project.get("name", "freeborn-mesh"))

    entries, missing = _collect_entries(target_id, spec, REPO_ROOT, bin_dir)
    archive_name = f"{name}-{version}-{target_id}.{fmt}"
    archive_path = out_dir / archive_name
    sums_path = out_dir / "SHA256SUMS"

    if dry_run:
        print(f"[dry-run] target={target_id} status={status} format={fmt}")
        print(f"[dry-run] source_epoch={source_epoch}")
        print(f"[dry-run] output={archive_path}")
        print(f"[dry-run] checksums={sums_path}")
        if status not in PACKAGEABLE_STATUSES:
            print(
                f"[dry-run] note: target '{target_id}' is '{status}' (not yet buildable)."
            )
        for src, arcname in entries:
            print(f"[dry-run]   include {src} -> {arcname}")
        for miss in missing:
            print(f"[dry-run]   missing {miss}")
        return 0

    if status not in PACKAGEABLE_STATUSES:
        print(
            f"error: target '{target_id}' has status '{status}' and cannot be packaged yet.",
            file=sys.stderr,
        )
        return 2

    if fmt != "tar.gz":
        print(
            f"error: format '{fmt}' for target '{target_id}' is not automated by package.py yet.",
            file=sys.stderr,
        )
        return 2

    if missing:
        print("error: missing required build artifacts:", file=sys.stderr)
        for miss in missing:
            print(f"  - {miss}", file=sys.stderr)
        return 1

    build_deterministic_targz(archive_path, entries, mtime=source_epoch)
    write_sha256sums(sums_path, [archive_path], base_dir=out_dir)
    print(f"packaged: {archive_path}")
    print(f"checksums: {sums_path}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Deterministic packager for Freeborn Mesh release targets."
    )
    parser.add_argument(
        "--manifest",
        type=Path,
        default=REPO_ROOT / "packaging" / "release.toml",
        help="Path to release matrix TOML (default: packaging/release.toml).",
    )
    parser.add_argument(
        "--list",
        action="store_true",
        help="List all declared targets and their status.",
    )
    parser.add_argument(
        "--target",
        help="Target id from release.toml to inspect or package.",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Print planned packaging steps without writing output files.",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=REPO_ROOT / "dist",
        help="Directory for generated archives and SHA256SUMS (default: dist).",
    )
    parser.add_argument(
        "--bin-dir",
        type=Path,
        default=None,
        help="Optional directory containing pre-built binaries.",
    )
    parser.add_argument(
        "--source-epoch",
        type=int,
        default=None,
        help="Override mtime epoch for deterministic archives.",
    )
    args = parser.parse_args(argv)

    try:
        manifest = load_toml(args.manifest)
    except TomlUnavailableError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    except FileNotFoundError:
        print(f"error: manifest not found: {args.manifest}", file=sys.stderr)
        return 2

    if args.list or not args.target:
        return _list_targets(manifest)

    source_epoch = _resolve_source_epoch(manifest, args.source_epoch)
    return _package_target(
        manifest=manifest,
        target_id=args.target,
        out_dir=args.out_dir,
        bin_dir=args.bin_dir,
        dry_run=args.dry_run,
        source_epoch=source_epoch,
    )


if __name__ == "__main__":
    raise SystemExit(main())
