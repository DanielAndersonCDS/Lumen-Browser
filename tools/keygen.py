#!/usr/bin/env python3
"""Create the signing key pair for Lumen auto-updates. Run this ONCE, on your own machine.

  pip install cryptography
  python tools/keygen.py

It writes:
  assets/update_pub.key        32-byte PUBLIC key. Build it into Lumen (commit this file).
  lumen_update_private.b64     PRIVATE key (base64). NEVER commit or share it.
                               Put its contents in the GitHub secret LUMEN_SIGNING_KEY, then keep a
                               backup somewhere safe (password manager). Lose it and existing installs
                               can never be updated again; leak it and anyone can push code to your users.
"""
import base64, pathlib, sys
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives import serialization

root = pathlib.Path(__file__).resolve().parent.parent
priv_path = root / "lumen_update_private.b64"
if priv_path.exists():
    sys.exit(f"{priv_path.name} already exists. Refusing to overwrite your key.")
key = Ed25519PrivateKey.generate()
seed = key.private_bytes(serialization.Encoding.Raw, serialization.PrivateFormat.Raw, serialization.NoEncryption())
pub = key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
priv_path.write_text(base64.b64encode(seed).decode() + "\n")
(root / "assets" / "update_pub.key").write_bytes(pub)
print("Wrote assets/update_pub.key (public) and lumen_update_private.b64 (PRIVATE, keep secret).")
