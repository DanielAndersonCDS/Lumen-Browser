#!/usr/bin/env python3
"""Sign a Lumen release binary.   python tools/sign_release.py target/release/lumen.exe v0.2.0

Reads the private key from the LUMEN_SIGNING_KEY environment variable (base64) or, if unset,
from lumen_update_private.b64. Writes <exe>.sig next to the exe (64 raw bytes).
The signature covers the version AND the file hash, so an old signed build cannot be replayed
under a newer version number.
"""
import base64, hashlib, os, pathlib, sys
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

if len(sys.argv) != 3:
    sys.exit(__doc__)
exe, version = pathlib.Path(sys.argv[1]), sys.argv[2].lstrip("v")
b64 = os.environ.get("LUMEN_SIGNING_KEY") or (pathlib.Path(__file__).resolve().parent.parent / "lumen_update_private.b64").read_text()
key = Ed25519PrivateKey.from_private_bytes(base64.b64decode(b64.strip()))
msg = b"lumen-update-v1\n" + version.encode() + b"\n" + hashlib.sha256(exe.read_bytes()).hexdigest().encode()
sig = key.sign(msg)
pathlib.Path(str(exe) + ".sig").write_bytes(sig)
print(f"signed {exe.name} as version {version}")
