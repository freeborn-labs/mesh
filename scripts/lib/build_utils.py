"""Stdlib-only build and deterministic packaging helpers for Freeborn Mesh.

Requires Python 3.11+ (uses stdlib ``tomllib``).
"""

from __future__ import annotations

import datetime
import gzip
import hashlib
import io
import os
import shutil
import stat
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile
from pathlib import Path
from typing import Any, Mapping, Sequence

# ZIP timestamps cannot represent dates before 1980-01-01 00:00:00.
_ZIP_MIN_EPOCH = 315532800


def load_toml(path: Path) -> dict[str, Any]:
    """Load a TOML file using stdlib ``tomllib``."""
    with path.open("rb") as fh:
        data = tomllib.load(fh)
    if not isinstance(data, dict):
        raise ValueError(f"Expected TOML table at root of {path}")
    return data


def read_workspace_version(repo_root: Path) -> str:
    """Read ``[workspace.package].version`` dynamically from root ``Cargo.toml``."""
    cargo_toml = repo_root / "Cargo.toml"
    data = load_toml(cargo_toml)
    version = data.get("workspace", {}).get("package", {}).get("version")
    if not isinstance(version, str) or not version.strip():
        raise ValueError(f"Missing [workspace.package].version in {cargo_toml}")
    return version.strip()


def resolve_source_date_epoch(
    explicit: int | None = None,
    repo_root: Path | None = None,
) -> int:
    """Resolve deterministic build timestamp epoch.

    Precedence:
      1. explicit CLI override
      2. ``SOURCE_DATE_EPOCH`` environment variable
      3. ``git log -1 --format=%ct``
      4. ``0``
    """
    if explicit is not None:
        return int(explicit)

    env_val = os.environ.get("SOURCE_DATE_EPOCH")
    if env_val is not None and env_val.strip() != "":
        return int(env_val.strip())

    if repo_root is not None:
        result = subprocess.run(
            ["git", "log", "-1", "--format=%ct"],
            cwd=repo_root,
            check=False,
            capture_output=True,
            text=True,
        )
        if result.returncode == 0:
            raw = result.stdout.strip()
            if raw.isdigit():
                return int(raw)

    return 0


def epoch_to_iso8601(epoch: int) -> str:
    """Convert a Unix epoch timestamp to deterministic UTC ISO-8601 format."""
    dt = datetime.datetime.fromtimestamp(epoch, tz=datetime.timezone.utc)
    return dt.strftime("%Y-%m-%dT%H:%M:%SZ")


def sha256_file(path: Path) -> str:
    """Compute lowercase hex SHA-256 digest of a file."""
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
    """Format a sorted ``SHA256SUMS.txt`` manifest."""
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
    """Write a sorted ``SHA256SUMS.txt`` file and return its contents."""
    content = format_sha256sums(paths, base_dir=base_dir)
    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_text(content, encoding="utf-8")
    return content


def normalize_mode(source_path: Path | None, override: int | None = None) -> int:
    """Normalize archive permissions to ``0o755`` (executable) or ``0o644``."""
    if override is not None:
        return 0o755 if (override & 0o111) else 0o644
    if source_path is None:
        return 0o644
    mode = os.stat(source_path).st_mode
    if mode & (stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH):
        return 0o755
    return 0o644


def render_template(text: str, replacements: Mapping[str, str]) -> str:
    """Replace ``{{KEY}}`` placeholders in text."""
    rendered = text
    for key, value in replacements.items():
        rendered = rendered.replace(f"{{{{{key}}}}}", value)
    return rendered


def build_deterministic_targz_bytes(
    items: Sequence[tuple[str, bytes, int]],
    mtime: int = 0,
) -> bytes:
    """Return bytes of a reproducible ``.tar.gz`` from ``(arcname, data, mode)`` tuples."""
    sorted_items = sorted(items, key=lambda item: item[0].lstrip("/"))
    buf = io.BytesIO()
    with gzip.GzipFile(
        filename="",
        mode="wb",
        fileobj=buf,
        mtime=mtime,
    ) as gz_fh:
        with tarfile.open(fileobj=gz_fh, mode="w", format=tarfile.USTAR_FORMAT) as tf:
            for arcname_raw, data, mode in sorted_items:
                arcname = arcname_raw.lstrip("/")
                info = tarfile.TarInfo(name=arcname)
                info.size = len(data)
                info.mtime = mtime
                info.uid = 0
                info.gid = 0
                info.uname = ""
                info.gname = ""
                info.mode = 0o755 if (mode & 0o111) else 0o644
                info.type = tarfile.REGTYPE
                tf.addfile(info, io.BytesIO(data))
    return buf.getvalue()


def build_deterministic_targz(
    output_path: Path,
    files: Sequence[tuple[Path, str]],
    mtime: int = 0,
) -> Path:
    """Create a reproducible ``.tar.gz`` archive with sorted, normalized entries."""
    items: list[tuple[str, bytes, int]] = []
    for source_path, archive_path in files:
        mode = normalize_mode(source_path)
        items.append((archive_path, source_path.read_bytes(), mode))
    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_bytes(build_deterministic_targz_bytes(items, mtime=mtime))
    return output_path


def _zip_datetime(mtime: int) -> tuple[int, int, int, int, int, int]:
    clamped = max(mtime, _ZIP_MIN_EPOCH)
    dt = datetime.datetime.fromtimestamp(clamped, tz=datetime.timezone.utc)
    return (dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second)


def build_deterministic_zip(
    output_path: Path,
    items: Sequence[tuple[str, bytes, int]],
    mtime: int = 0,
) -> Path:
    """Create a reproducible ``.zip`` archive from ``(arcname, data, mode)`` tuples."""
    output_path.parent.mkdir(parents=True, exist_ok=True)
    sorted_items = sorted(items, key=lambda item: item[0].lstrip("/"))
    date_time = _zip_datetime(mtime)

    with zipfile.ZipFile(
        output_path,
        mode="w",
        compression=zipfile.ZIP_DEFLATED,
        compresslevel=9,
    ) as zf:
        for arcname_raw, data, mode in sorted_items:
            arcname = arcname_raw.lstrip("/")
            info = zipfile.ZipInfo(filename=arcname, date_time=date_time)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 3  # Unix
            norm_mode = 0o755 if (mode & 0o111) else 0o644
            info.external_attr = (stat.S_IFREG | norm_mode) << 16
            zf.writestr(info, data)
    return output_path


def _ar_member(name: str, data: bytes, mtime: int) -> bytes:
    header = (
        f"{name:<16}{mtime:<12}{0:<6}{0:<6}{0o100644:<8o}{len(data):<10}`\n"
    ).encode("ascii")
    assert len(header) == 60
    padding = b"\n" if (len(data) % 2 == 1) else b""
    return header + data + padding


def build_deterministic_deb(
    output_path: Path,
    control_items: Sequence[tuple[str, bytes, int]],
    data_items: Sequence[tuple[str, bytes, int]],
    mtime: int = 0,
) -> Path:
    """Create a reproducible Debian ``.deb`` (``ar``) package with stdlib only."""
    output_path.parent.mkdir(parents=True, exist_ok=True)
    debian_binary = b"2.0\n"
    control_tar_gz = build_deterministic_targz_bytes(control_items, mtime=mtime)
    data_tar_gz = build_deterministic_targz_bytes(data_items, mtime=mtime)

    payload = b"".join(
        [
            b"!<arch>\n",
            _ar_member("debian-binary", debian_binary, mtime),
            _ar_member("control.tar.gz", control_tar_gz, mtime),
            _ar_member("data.tar.gz", data_tar_gz, mtime),
        ]
    )
    output_path.write_bytes(payload)
    return output_path


def try_minisign(target_path: Path, env: Mapping[str, str] | None = None) -> Path | None:
    """Sign ``target_path`` with ``minisign`` if ``MINISIGN_SECRET_KEY`` is configured.

    ``MINISIGN_SECRET_KEY`` may be either a path to a secret key file or raw
    key content. Returns the path to ``<target_path>.minisig`` if signed, or
    ``None`` when skipped cleanly.
    """
    environ = env if env is not None else os.environ
    secret_key = environ.get("MINISIGN_SECRET_KEY", "").strip()
    if not secret_key:
        print(
            "[sign] skipping minisign: MINISIGN_SECRET_KEY is not set",
        )
        return None

    minisign_bin = shutil.which("minisign")
    if minisign_bin is None:
        print(
            "[sign] skipping minisign: 'minisign' binary not found in PATH",
        )
        return None

    sig_path = target_path.with_name(target_path.name + ".minisig")
    temp_key_path: Path | None = None
    try:
        candidate = Path(secret_key)
        if candidate.is_file():
            key_path = candidate
        else:
            fd, raw_tmp = tempfile.mkstemp(prefix="freeborn-minisign-", suffix=".key")
            temp_key_path = Path(raw_tmp)
            os.chmod(temp_key_path, 0o600)
            with os.fdopen(fd, "w", encoding="utf-8") as fh:
                fh.write(secret_key + "\n")
            key_path = temp_key_path

        cmd = [
            minisign_bin,
            "-Sm",
            str(target_path),
            "-s",
            str(key_path),
            "-x",
            str(sig_path),
        ]
        result = subprocess.run(cmd, check=False, capture_output=True, text=True)
        if result.returncode != 0:
            raise RuntimeError(
                f"minisign failed (exit {result.returncode}): {result.stderr.strip()}"
            )
        print(f"[sign] wrote signature: {sig_path}")
        return sig_path
    finally:
        if temp_key_path is not None and temp_key_path.exists():
            temp_key_path.unlink()
