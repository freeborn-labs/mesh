"""Stdlib build and packaging helpers for Freeborn Mesh.

Requires Python 3.11+ for TOML parsing via stdlib ``tomllib`` (with an optional
``tomli`` fallback when installed on older Python interpreters).
"""

from __future__ import annotations

import gzip
import hashlib
import os
import stat
import tarfile
from pathlib import Path
from typing import Any, Sequence


class TomlUnavailableError(RuntimeError):
    """Raised when no TOML parser is available on Python < 3.11."""


def load_toml(path: Path) -> dict[str, Any]:
    """Load a TOML file using stdlib ``tomllib`` (or ``tomli`` if installed).

    Raises ``TomlUnavailableError`` with an actionable message on Python < 3.11
    when ``tomli`` is not available.
    """
    try:
        import tomllib  # type: ignore[import-not-found]
    except ModuleNotFoundError:
        try:
            import tomli as tomllib  # type: ignore[import-not-found,no-redef]
        except ModuleNotFoundError as exc:
            raise TomlUnavailableError(
                "Python 3.11+ (stdlib tomllib) is required to parse "
                f"{path}. Upgrade Python or install 'tomli' in this environment."
            ) from exc

    with path.open("rb") as fh:
        data = tomllib.load(fh)
    if not isinstance(data, dict):
        raise ValueError(f"Expected TOML table at root of {path}")
    return data


def sha256_file(path: Path) -> str:
    """Compute the lowercase hex SHA-256 digest of a file."""
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


def format_sha256sums(
    paths: Sequence[Path],
    base_dir: Path | None = None,
) -> str:
    """Format a deterministic ``SHA256SUMS`` manifest sorted by relative path."""
    rows: list[tuple[str, str]] = []
    for path in paths:
        label = (
            path.relative_to(base_dir).as_posix()
            if base_dir is not None
            else path.name
        )
        rows.append((label, sha256_file(path)))
    rows.sort(key=lambda item: item[0])
    return "".join(f"{digest}  {label}\n" for label, digest in rows)


def write_sha256sums(
    output_path: Path,
    paths: Sequence[Path],
    base_dir: Path | None = None,
) -> str:
    """Write a deterministic ``SHA256SUMS`` file and return its contents."""
    content = format_sha256sums(paths, base_dir=base_dir)
    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_text(content, encoding="utf-8")
    return content


def _normalize_mode(source_path: Path) -> int:
    """Preserve only the executable bit for deterministic archive permissions."""
    mode = os.stat(source_path).st_mode
    if mode & (stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH):
        return 0o755
    return 0o644


def build_deterministic_targz(
    output_path: Path,
    files: Sequence[tuple[Path, str]],
    mtime: int = 0,
) -> Path:
    """Create a reproducible ``.tar.gz`` archive with sorted, normalized entries.

    Each item in ``files`` is ``(source_path, archive_path)``. Entry order is
    sorted by ``archive_path``, and ``mtime``, ``uid``, ``gid``, ``uname``, and
    ``gname`` are normalized for byte-for-byte reproducibility.
    """
    output_path.parent.mkdir(parents=True, exist_ok=True)
    sorted_files = sorted(files, key=lambda item: item[1])

    with output_path.open("wb") as raw_fh:
        with gzip.GzipFile(
            filename="",
            mode="wb",
            fileobj=raw_fh,
            mtime=mtime,
        ) as gz_fh:
            with tarfile.open(fileobj=gz_fh, mode="w", format=tarfile.USTAR_FORMAT) as tf:
                for source_path, archive_path in sorted_files:
                    arcname = archive_path.lstrip("/")
                    data = source_path.read_bytes()
                    info = tarfile.TarInfo(name=arcname)
                    info.size = len(data)
                    info.mtime = mtime
                    info.uid = 0
                    info.gid = 0
                    info.uname = ""
                    info.gname = ""
                    info.mode = _normalize_mode(source_path)
                    info.type = tarfile.REGTYPE
                    import io

                    tf.addfile(info, io.BytesIO(data))

    return output_path
