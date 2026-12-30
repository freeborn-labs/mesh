import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from nacl.signing import SigningKey

from operator_policy import update


class PolicyTest(unittest.TestCase):
    def test_ambiguous_policy_is_never_rewritten(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "policy"
            peer = bytes(SigningKey.generate().verify_key).hex()
            for extra in ('"relay_enabled":false', '"unsupported":1'):
                raw = '{"version":1,"paired_peers":[],"relay_enabled":true,' + extra + '}'
                path.write_text(raw)
                path.chmod(0o600)
                with self.assertRaises(ValueError):
                    update(path, None, peer)
                self.assertEqual(path.read_text(), raw)

    def test_atomic_replacement_and_revocation(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "policy"
            old, new = [bytes(SigningKey.generate().verify_key).hex() for _ in range(2)]
            policy = dict(version=1, paired_peers=[old], relay_enabled=True)
            path.write_text(json.dumps(policy))
            path.chmod(0o600)
            with path.open() as original:
                update(path, old, new)
                self.assertEqual(json.load(original), policy)
            policy["paired_peers"] = [new]
            self.assertEqual(json.loads(path.read_text()), policy)
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            for invalid in ("00" * 32, new, "invalid"):
                with self.assertRaises(ValueError):
                    update(path, new, invalid)
                self.assertEqual(json.loads(path.read_text()), policy)
            update(path, new, None)
            self.assertEqual(json.loads(path.read_text())["paired_peers"], [])
            update(path, None, old)
            self.assertEqual(json.loads(path.read_text())["paired_peers"], [old])
