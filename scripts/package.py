#!/usr/bin/env python3
"""Deterministic release packaging CLI for Freeborn Mesh.

Uses Python 3.11+ stdlib only. Reads metadata and target layouts from
``packaging/release.toml`` and reads the release version dynamically from
root ``Cargo.toml`` (unless ``--version-override`` is passed).
"""

from __future__ import annotations

import argparse
import json
import shutil
import sys
from pathlib import Path
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent
LIB_DIR = SCRIPT_DIR / "lib"
if str(LIB_DIR) not in sys.path:
    sys.path.insert(0, str(LIB_DIR))

from build_utils import (  # noqa: E402
    build_deterministic_deb,
    build_deterministic_targz_bytes,
    build_deterministic_zip,
    epoch_to_iso8601,
    load_toml,
    normalize_mode,
    read_workspace_version,
    render_template,
    resolve_source_date_epoch,
    sha256_file,
    try_minisign,
    write_sha256sums,
)

RELEASE_ARCHIVE_SUFFIXES = (
    ".tar.gz",
    ".zip",
    ".deb",
    ".AppImage",
    ".dmg",
    ".msi",
    ".exe",
    ".apk",
    ".aab",
    ".ipa",
    ".blockmap",
)

IGNORED_DIST_NAMES = {
    "SHA256SUMS.txt",
    "SHA256SUMS.txt.minisig",
    "latest.json",
}


def _resolve_version(repo_root: Path, override: str | None) -> str:
    if override is not None and override.strip():
        return override.strip().lstrip("v")
    return read_workspace_version(repo_root)


def _find_binary(
    repo_root: Path,
    rust_target: str | None,
    binary_name: str,
    bin_dir: Path | None,
) -> Path | None:
    if bin_dir is not None:
        candidate = bin_dir / binary_name
        if candidate.is_file():
            return candidate
        return None

    candidates: list[Path] = []
    if rust_target:
        candidates.append(repo_root / "target" / rust_target / "release" / binary_name)
    candidates.append(repo_root / "target" / "release" / binary_name)
    for candidate in candidates:
        if candidate.is_file():
            return candidate
    return None


def _package_linux(
    manifest: dict[str, Any],
    version: str,
    out_dir: Path,
    bin_dir: Path | None,
    source_epoch: int,
    strict: bool,
) -> dict[str, Path]:
    app = manifest["app"]
    slug = str(app.get("slug", "freeborn-mesh"))
    spec = manifest["targets"]["linux"]
    binaries: list[str] = list(spec.get("binaries", []))
    extra_files: list[str] = list(spec.get("extra_files", []))
    arches: list[dict[str, Any]] = list(spec.get("arches", []))

    emitted: dict[str, Path] = {}
    for arch_spec in arches:
        target_id = str(arch_spec["id"])
        rust_target = str(arch_spec["rust_target"])
        items: list[tuple[str, bytes, int]] = []
        missing_bins: list[str] = []

        for binary in binaries:
            src = _find_binary(REPO_ROOT, rust_target, binary, bin_dir)
            if src is not None:
                items.append((f"{target_id}/bin/{binary}", src.read_bytes(), 0o755))
            else:
                missing_bins.append(binary)

        if missing_bins:
            msg = (
                f"[linux] {target_id}: missing compiled binaries {missing_bins} "
                f"(expected under target/{rust_target}/release/)"
            )
            if strict:
                raise FileNotFoundError(msg)
            print(f"[warn] {msg}; packaging service unit and docs only", file=sys.stderr)

        for rel_path in extra_files:
            src = REPO_ROOT / rel_path
            if src.is_file():
                items.append(
                    (f"{target_id}/{src.name}", src.read_bytes(), normalize_mode(src))
                )
            elif strict:
                raise FileNotFoundError(f"[linux] missing extra file: {src}")

        archive_name = f"{slug}-{version}-{target_id}.tar.gz"
        archive_path = out_dir / archive_name
        out_dir.mkdir(parents=True, exist_ok=True)
        archive_path.write_bytes(
            build_deterministic_targz_bytes(items, mtime=source_epoch)
        )
        emitted[target_id] = archive_path
        print(f"[packaged] {archive_path}")

    return emitted


def _package_tauri(
    manifest: dict[str, Any],
    out_dir: Path,
    strict: bool,
) -> dict[str, Path]:
    spec = manifest["targets"].get("tauri", {})
    tauri_dir = REPO_ROOT / str(spec.get("tauri_dir", "apps/mesh-gui/src-tauri"))
    target_root = tauri_dir / "target"
    extensions = tuple(
        spec.get(
            "artifact_extensions",
            (".dmg", ".AppImage", ".deb", ".msi", ".exe", ".apk", ".aab", ".ipa"),
        )
    )

    out_dir.mkdir(parents=True, exist_ok=True)
    emitted: dict[str, Path] = {}
    found: list[Path] = []

    if target_root.is_dir():
        for bundle_dir in sorted(p for p in target_root.rglob("bundle") if p.is_dir()):
            for path in sorted(p for p in bundle_dir.rglob("*") if p.is_file()):
                if any(path.name.endswith(ext) for ext in extensions):
                    found.append(path)

    seen_names: set[str] = set()
    for src in found:
        dest_name = src.name
        if dest_name in seen_names:
            # Disambiguate rare duplicate filenames across target triples.
            try:
                rel_parts = src.relative_to(target_root).parts
                prefix = rel_parts[0] if len(rel_parts) > 1 else src.parent.name
            except ValueError:
                prefix = src.parent.name
            dest_name = f"{prefix}-{src.name}"
        seen_names.add(dest_name)

        dest = out_dir / dest_name
        if src.resolve() != dest.resolve():
            shutil.copy2(src, dest)
        key = f"tauri-{dest_name}"
        emitted[key] = dest
        print(f"[collected] {dest}")

    if not emitted:
        msg = (
            f"[tauri] no Tauri v2 bundle artifacts found under "
            f"{target_root}/**/bundle/"
        )
        if strict:
            raise FileNotFoundError(msg)
        print(f"[warn] {msg}; skipping", file=sys.stderr)

    return emitted


def _package_desktop(
    manifest: dict[str, Any],
    version: str,
    out_dir: Path,
    source_epoch: int,
    strict: bool,
) -> dict[str, Path]:
    app = manifest["app"]
    slug = str(app.get("slug", "freeborn-mesh"))
    spec = manifest["targets"]["desktop"]
    release_dir = REPO_ROOT / str(spec.get("artifacts_dir", "apps/desktop/release"))
    fallback_dir = REPO_ROOT / str(spec.get("fallback_dir", "apps/desktop/dist"))
    extensions = tuple(spec.get("artifact_extensions", RELEASE_ARCHIVE_SUFFIXES))

    out_dir.mkdir(parents=True, exist_ok=True)
    emitted: dict[str, Path] = {}

    if release_dir.is_dir():
        found = sorted(
            p
            for p in release_dir.iterdir()
            if p.is_file() and any(p.name.endswith(ext) for ext in extensions)
        )
        for src in found:
            dest = out_dir / src.name
            if src.resolve() != dest.resolve():
                shutil.copy2(src, dest)
            key = f"desktop-{src.name}"
            emitted[key] = dest
            print(f"[collected] {dest}")
        if emitted:
            return emitted

    if strict:
        raise FileNotFoundError(
            f"[desktop] no installer artifacts found in {release_dir}"
        )

    if fallback_dir.is_dir():
        items: list[tuple[str, bytes, int]] = []
        for path in sorted(p for p in fallback_dir.rglob("*") if p.is_file()):
            rel = path.relative_to(fallback_dir).as_posix()
            items.append((f"desktop-dist/{rel}", path.read_bytes(), normalize_mode(path)))
        if items:
            archive_path = out_dir / f"{slug}-{version}-desktop-dist.tar.gz"
            archive_path.write_bytes(
                build_deterministic_targz_bytes(items, mtime=source_epoch)
            )
            emitted["desktop-dist"] = archive_path
            print(
                f"[warn] [desktop] {release_dir} not found; packaged fallback from {fallback_dir}",
                file=sys.stderr,
            )
            print(f"[packaged] {archive_path}")
            return emitted

    print(
        f"[warn] [desktop] neither {release_dir} nor {fallback_dir} contains artifacts; skipping",
        file=sys.stderr,
    )
    return emitted


def _package_android_root_zip(
    manifest: dict[str, Any],
    version: str,
    out_dir: Path,
    bin_dir: Path | None,
    source_epoch: int,
    strict: bool,
) -> dict[str, Path]:
    app = manifest["app"]
    slug = str(app.get("slug", "freeborn-mesh"))
    spec = manifest["targets"]["android_root_zip"]
    arch = str(spec.get("arch", "arm64-v8a"))
    rust_target = str(spec.get("rust_target", "aarch64-linux-android"))
    template_dir = REPO_ROOT / str(spec.get("template_dir", "packaging/android-root-zip"))
    binaries: list[str] = list(spec.get("binaries", ["freeborn-meshd"]))

    if not template_dir.is_dir():
        raise FileNotFoundError(f"[android-root-zip] missing template dir: {template_dir}")

    parts = version.split("-", 1)[0].split(".")
    try:
        major, minor, patch = (int(parts[i]) if i < len(parts) else 0 for i in range(3))
        version_code = str(major * 10000 + minor * 100 + patch)
    except ValueError:
        version_code = "1"
    replacements = {
        "VERSION": version,
        "VERSION_CODE": version_code,
        "ARCH": arch,
        "APP_NAME": str(app.get("name", "Freeborn Mesh")),
        "APP_ID": str(app.get("id", "dev.freeborn.mesh")),
    }
    items: list[tuple[str, bytes, int]] = []

    for path in sorted(p for p in template_dir.rglob("*") if p.is_file()):
        rel = path.relative_to(template_dir).as_posix()
        raw = path.read_bytes()
        try:
            rendered = render_template(raw.decode("utf-8"), replacements).encode("utf-8")
        except UnicodeDecodeError:
            rendered = raw
        mode = 0o755 if rel.endswith(".sh") else normalize_mode(path)
        items.append((rel, rendered, mode))

    for binary in binaries:
        src = _find_binary(REPO_ROOT, rust_target, binary, bin_dir)
        if src is not None:
            items.append((f"system/bin/{binary}", src.read_bytes(), 0o755))
        else:
            msg = (
                f"[android-root-zip] missing binary {binary} "
                f"(expected under target/{rust_target}/release/)"
            )
            if strict:
                raise FileNotFoundError(msg)
            print(f"[warn] {msg}; packaging module template only", file=sys.stderr)

    archive_path = out_dir / f"{slug}-{version}-android-root-{arch}.zip"
    build_deterministic_zip(archive_path, items, mtime=source_epoch)
    print(f"[packaged] {archive_path}")
    return {"android-root-zip": archive_path}


def _package_ios_deb(
    manifest: dict[str, Any],
    version: str,
    out_dir: Path,
    bin_dir: Path | None,
    source_epoch: int,
    strict: bool,
) -> dict[str, Path]:
    app = manifest["app"]
    slug = str(app.get("slug", "freeborn-mesh"))
    spec = manifest["targets"]["ios_deb"]
    rust_target = str(spec.get("rust_target", "aarch64-apple-ios"))
    template_dir = REPO_ROOT / str(spec.get("template_dir", "packaging/ios-deb"))
    binaries: list[str] = list(spec.get("binaries", ["freeborn-meshd"]))
    arches: list[dict[str, Any]] = list(spec.get("arches", []))

    if not template_dir.is_dir():
        raise FileNotFoundError(f"[ios-deb] missing template dir: {template_dir}")

    emitted: dict[str, Path] = {}
    for arch_spec in arches:
        target_id = str(arch_spec["id"])
        arch = str(arch_spec["arch"])
        prefix = str(arch_spec.get("prefix", ""))
        prefix_clean = prefix.strip("/")
        replacements = {
            "VERSION": version,
            "ARCH": arch,
            "PREFIX": prefix,
            "APP_NAME": str(app.get("name", "Freeborn Mesh")),
            "APP_ID": str(app.get("id", "dev.freeborn.mesh")),
        }

        control_items: list[tuple[str, bytes, int]] = []
        data_items: list[tuple[str, bytes, int]] = []

        for path in sorted(p for p in template_dir.rglob("*") if p.is_file()):
            rel = path.relative_to(template_dir).as_posix()
            raw = path.read_bytes()
            try:
                rendered = render_template(raw.decode("utf-8"), replacements).encode("utf-8")
            except UnicodeDecodeError:
                rendered = raw

            if rel.startswith("DEBIAN/"):
                name = rel.split("/", 1)[1]
                mode = 0o755 if name in {"postinst", "prerm", "preinst", "postrm"} else 0o644
                control_items.append((name, rendered, mode))
            elif rel == "control":
                if (template_dir / "DEBIAN" / "control").is_file():
                    continue
                control_items.append(("control", rendered, 0o644))
            elif rel.startswith("LaunchDaemons/"):
                arc_prefix = f"{prefix_clean}/" if prefix_clean else ""
                data_items.append((f"{arc_prefix}Library/{rel}", rendered, 0o644))
            else:
                arc_prefix = f"{prefix_clean}/" if prefix_clean else ""
                data_items.append(
                    (f"{arc_prefix}usr/share/freeborn-mesh/{rel}", rendered, normalize_mode(path))
                )

        for binary in binaries:
            src = _find_binary(REPO_ROOT, rust_target, binary, bin_dir)
            if src is not None:
                arc_prefix = f"{prefix_clean}/" if prefix_clean else ""
                data_items.append(
                    (f"{arc_prefix}usr/bin/{binary}", src.read_bytes(), 0o755)
                )
            else:
                msg = (
                    f"[ios-deb] {arch}: missing binary {binary} "
                    f"(expected under target/{rust_target}/release/)"
                )
                if strict:
                    raise FileNotFoundError(msg)
                print(f"[warn] {msg}; packaging control/template layout only", file=sys.stderr)

        archive_path = out_dir / f"{slug}-{version}-{arch}.deb"
        build_deterministic_deb(
            archive_path,
            control_items=control_items,
            data_items=data_items,
            mtime=source_epoch,
        )
        emitted[target_id] = archive_path
        print(f"[packaged] {archive_path}")

    return emitted


def _discover_dist_artifacts(out_dir: Path) -> dict[str, Path]:
    found: dict[str, Path] = {}
    if not out_dir.is_dir():
        return found
    for path in sorted(p for p in out_dir.iterdir() if p.is_file()):
        if path.name in IGNORED_DIST_NAMES or path.name.endswith(".minisig"):
            continue
        if any(path.name.endswith(suffix) for suffix in RELEASE_ARCHIVE_SUFFIXES):
            found[path.stem] = path
    return found


def _write_release_manifests(
    manifest: dict[str, Any],
    version: str,
    out_dir: Path,
    emitted: dict[str, Path],
    source_epoch: int,
) -> None:
    app = manifest["app"]
    downloads_base = str(app["downloads_base_url"]).rstrip("/")
    repository = str(app.get("repository", "https://github.com/freeborn-labs/mesh")).rstrip("/")
    tag = f"v{version}"
    version_base_url = f"{downloads_base}/{tag}"

    artifact_paths = sorted(emitted.values(), key=lambda p: p.name)
    sums_path = out_dir / "SHA256SUMS.txt"
    write_sha256sums(sums_path, artifact_paths, base_dir=out_dir)
    print(f"[checksums] {sums_path}")

    sig_path = try_minisign(sums_path)
    signature_url = f"{version_base_url}/{sig_path.name}" if sig_path is not None else None

    platforms: dict[str, dict[str, Any]] = {}
    for target_key in sorted(emitted.keys()):
        path = emitted[target_key]
        platforms[target_key] = {
            "filename": path.name,
            "url": f"{version_base_url}/{path.name}",
            "sha256": sha256_file(path),
            "size_bytes": path.stat().st_size,
        }

    latest_payload = {
        "version": version,
        "published_at": epoch_to_iso8601(source_epoch),
        "notes_url": f"{repository}/releases/tag/{tag}",
        "checksums_url": f"{version_base_url}/SHA256SUMS.txt",
        "signature_url": signature_url,
        "platforms": platforms,
    }
    latest_path = out_dir / "latest.json"
    latest_path.write_text(
        json.dumps(latest_payload, indent=2, sort_keys=False) + "\n",
        encoding="utf-8",
    )
    print(f"[manifest] {latest_path}")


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
        "--target",
        choices=("linux", "tauri", "desktop", "android-root-zip", "ios-deb", "all"),
        default=None,
        help="Release target group to package.",
    )
    parser.add_argument(
        "--finalize",
        action="store_true",
        help="Compute SHA256SUMS.txt, optional minisign signature, and latest.json for existing files in --out-dir.",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=REPO_ROOT / "dist",
        help="Output directory for release artifacts (default: dist).",
    )
    parser.add_argument(
        "--bin-dir",
        type=Path,
        default=None,
        help="Optional directory overriding pre-built binary lookup.",
    )
    parser.add_argument(
        "--version-override",
        default=None,
        help="Override release version instead of reading root Cargo.toml.",
    )
    parser.add_argument(
        "--source-epoch",
        type=int,
        default=None,
        help="Override SOURCE_DATE_EPOCH timestamp.",
    )
    parser.add_argument(
        "--strict",
        action="store_true",
        help="Fail instead of warning when compiled target binaries are missing.",
    )
    args = parser.parse_args(argv)

    if not args.finalize and args.target is None:
        parser.error("specify --target {linux,tauri,desktop,android-root-zip,ios-deb,all} or --finalize")

    manifest = load_toml(args.manifest)
    version = _resolve_version(REPO_ROOT, args.version_override)
    source_epoch = resolve_source_date_epoch(args.source_epoch, repo_root=REPO_ROOT)

    emitted: dict[str, Path] = {}
    if args.finalize:
        emitted = _discover_dist_artifacts(args.out_dir)
    else:
        targets = (
            ("linux", "tauri", "desktop", "android-root-zip", "ios-deb")
            if args.target == "all"
            else (args.target,)
        )
        for target in targets:
            if target == "linux":
                emitted.update(
                    _package_linux(manifest, version, args.out_dir, args.bin_dir, source_epoch, args.strict)
                )
            elif target == "tauri":
                emitted.update(_package_tauri(manifest, args.out_dir, args.strict))
            elif target == "desktop":
                emitted.update(
                    _package_desktop(manifest, version, args.out_dir, source_epoch, args.strict)
                )
            elif target == "android-root-zip":
                emitted.update(
                    _package_android_root_zip(manifest, version, args.out_dir, args.bin_dir, source_epoch, args.strict)
                )
            elif target == "ios-deb":
                emitted.update(
                    _package_ios_deb(manifest, version, args.out_dir, args.bin_dir, source_epoch, args.strict)
                )

    _write_release_manifests(manifest, version, args.out_dir, emitted, source_epoch)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
