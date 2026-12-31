"""Local operator policy maintenance. Requires PyNaCl and a trusted private directory."""
import argparse
import fcntl
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory

from nacl.bindings import crypto_core_ed25519_is_valid_point
from nacl.signing import SigningKey


def validate(peer):
    raw = bytes.fromhex(peer)
    if len(raw) != 32 or raw.hex() != peer or not crypto_core_ed25519_is_valid_point(raw):
        raise ValueError("expected a canonical Ed25519 PeerId")
    return peer


def private_file(path):
    if path.is_symlink() or not path.is_file() or path.stat().st_mode & 0o077:
        raise ValueError("expected a private regular file")


def unique_fields(pairs):
    data = dict(pairs)
    if len(data) != len(pairs):
        raise ValueError("duplicate policy field")
    return data


def update(path, remove, add):
    parent = path.parent
    if not path.is_absolute() or parent.is_symlink() or parent.stat().st_mode & 0o077:
        raise ValueError("use an absolute path inside a private directory")
    fd = os.open(parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        private_file(path)
        if path.stat().st_size > 65536:
            raise ValueError("oversized policy")
        with path.open("rb") as source:
            payload = source.read(65537)
        if len(payload) > 65536:
            raise ValueError("oversized policy")
        data = json.loads(payload, object_pairs_hook=unique_fields)
        if (set(data) != {"version", "paired_peers", "relay_enabled"}
                or type(data["version"]) is not int or data["version"] != 1
                or not isinstance(data["paired_peers"], list)
                or not isinstance(data["relay_enabled"], bool)):
            raise ValueError("expected a version 1 operator policy")
        peers = {validate(p) for p in data["paired_peers"]}
        if remove:
            peers.remove(validate(remove))
        if add:
            if add == remove or add in peers:
                raise ValueError("choose a fresh identity")
            peers.add(validate(add))
        data["paired_peers"] = sorted(peers)
        payload = json.dumps(data).encode()
        if len(payload) > 65536:
            raise ValueError("oversized policy")
        with TemporaryDirectory(dir=parent) as tmp:
            staged = Path(tmp) / "policy"
            with staged.open("xb") as stream:
                os.fchmod(stream.fileno(), 0o600)
                stream.write(payload)
                stream.flush()
                os.fsync(stream.fileno())
            staged.replace(path)
        os.fsync(fd)
    finally:
        os.close(fd)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    parser.add_argument("--peer-id", action="store_true", help="read a node seed and print its public ID")
    parser.add_argument("--remove")
    parser.add_argument("--add")
    args = parser.parse_args()
    if args.peer_id and args.remove is None and args.add is None:
        private_file(args.path)
        print(bytes(SigningKey(args.path.read_bytes()).verify_key).hex())
    elif not args.peer_id and (args.remove or args.add):
        update(args.path, args.remove, args.add)
    else:
        parser.error("select --peer-id or a policy edit")
