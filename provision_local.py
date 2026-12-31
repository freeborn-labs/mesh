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


def refresh(destination):
    """Renew a local self-signed leaf without changing its key or identity."""
    if destination.is_symlink() or destination.stat().st_mode & 0o077:
        raise ValueError("expected a private node directory")
    key = destination / "key.pem"
    cert = destination / "cert.pem"
    for path in (key, cert):
        if path.is_symlink() or not path.is_file() or path.stat().st_mode & 0o077:
            raise ValueError("expected private regular files")
    details = subprocess.check_output([
        "openssl", "x509", "-in", cert, "-noout", "-subject", "-issuer",
        "-nameopt", "RFC2253", "-ext", "basicConstraints",
    ], text=True).splitlines()
    if (not re.fullmatch(r"subject=CN=[a-z][a-z0-9-]{0,61}[a-z0-9]\.test", details[0])
            or details[1] != details[0].replace("subject=", "issuer=")
            or details[-1].strip() != "CA:FALSE"):
        raise ValueError("expected a self-signed local .test leaf")
    public = subprocess.check_output(["openssl", "pkey", "-in", key, "-passin", "pass:", "-pubout"])
    original = subprocess.check_output(["openssl", "x509", "-in", cert, "-pubkey", "-noout"])
    if public != original:
        raise ValueError("certificate and private key differ")
    subprocess.run(["openssl", "verify", "-no_check_time", "-check_ss_sig", "-trusted", cert, cert], check=True)
    with tempfile.TemporaryDirectory(dir=destination) as tmp:
        renewed = Path(tmp) / "cert.pem"
        subprocess.run([
            "openssl", "x509", "-in", cert, "-signkey", key, "-days", "30",
            "-set_serial", str(secrets.randbits(158) + 1), "-out", renewed,
        ], check=True)
        subprocess.run(["openssl", "verify", "-partial_chain", "-trusted", renewed, renewed], check=True)
        renewed.replace(cert)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    parser.add_argument("name", nargs="?")
    parser.add_argument("--refresh", action="store_true")
    args = parser.parse_args()
    os.umask(0o077)
    if args.refresh and args.name is None:
        refresh(args.destination)
    elif args.name and not args.refresh:
        provision(args.destination, args.name)
    else:
        parser.error("provide a new name or --refresh")
