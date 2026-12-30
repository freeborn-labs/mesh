"""Generate a new private Mesh node directory using OpenSSL 3."""
import argparse
import os
from pathlib import Path
import re
import secrets
import subprocess
import tempfile


def provision(destination, name):
    if not re.fullmatch(r"[a-z][a-z0-9-]{0,61}[a-z0-9]\.test", name):
        raise ValueError("use a local DNS name such as peer-a.test")
    destination = destination.resolve()
    if Path(__file__).resolve().parent in destination.parents:
        raise ValueError("choose a private location outside the checkout")
    destination.mkdir(mode=0o700)
    with tempfile.TemporaryDirectory(dir=destination) as tmp:
        config = Path(tmp) / "openssl.cnf"
        config.write_text("[req]\nprompt=no\ndistinguished_name=dn\n[dn]\nCN=" + name + "\n")
        subprocess.run([
            "openssl", "req", "-config", str(config), "-new", "-x509",
            "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-noenc",
            "-days", "30", "-addext", "subjectAltName=DNS:" + name,
            "-addext", "basicConstraints=critical,CA:FALSE",
            "-addext", "extendedKeyUsage=serverAuth,clientAuth",
            "-keyout", "key.pem", "-out", "cert.pem",
        ], cwd=destination, check=True)
    (destination / "seed").write_bytes(secrets.token_bytes(32))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    parser.add_argument("name")
    args = parser.parse_args()
    os.umask(0o077)
    provision(args.destination, args.name)
