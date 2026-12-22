"""Per-account envelope encryption for listening history (AES-256-GCM + scrypt + HKDF-SHA256).

Each encrypted account owns a random 256-bit data encryption key (DEK). The DEK is never stored in
plaintext on disk:
- In `account_keys`, it is wrapped under a KEK derived from the user's password via scrypt.
- In `sessions`, it is wrapped under a KEK derived from the session token via HKDF-SHA256
  (only SHA-256(token) is stored in SQLite; the plaintext token lives only on the user's device).
- In `pair_codes`, it is wrapped under a KEK derived from the one-time pairing code via HKDF-SHA256.
"""
import hashlib
import json
import os

# `cryptography` is loaded on first use: a server without an encrypted history starts without it.


def __getattr__(name: str):
    if name == "InvalidTag":
        from cryptography.exceptions import InvalidTag
        return InvalidTag
    raise AttributeError(name)


def _aesgcm(key: bytes):
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM
    return AESGCM(key)


def _invalid(what: str) -> Exception:
    from cryptography.exceptions import InvalidTag
    return InvalidTag(what)


DEK_BYTES = 32
NONCE_BYTES = 12
SALT_BYTES = 16
SCRYPT_N = 16384
SCRYPT_R = 8
SCRYPT_P = 1


def _aad(purpose: str, account: str) -> bytes:
    """Length-prefixed associated data so purpose and account boundaries are unambiguous."""
    p = purpose.encode("utf-8")
    a = account.encode("utf-8")
    return b"tapedeck:v1:" + f"{len(p)}:".encode() + p + b":" + f"{len(a)}:".encode() + a


def generate_dek() -> bytes:
    return os.urandom(DEK_BYTES)


def generate_salt() -> bytes:
    return os.urandom(SALT_BYTES)


def derive_password_kek(password: str, salt: bytes) -> bytes:
    return hashlib.scrypt(
        password.encode("utf-8"),
        salt=salt,
        n=SCRYPT_N,
        r=SCRYPT_R,
        p=SCRYPT_P,
        dklen=DEK_BYTES,
    )


def derive_token_kek(token: str, salt: bytes, purpose: str, account: str) -> bytes:
    from cryptography.hazmat.primitives import hashes
    from cryptography.hazmat.primitives.kdf.hkdf import HKDF
    return HKDF(
        algorithm=hashes.SHA256(),
        length=DEK_BYTES,
        salt=salt,
        info=_aad(purpose, account),
    ).derive(token.encode("utf-8"))


def wrap_dek(kek: bytes, dek: bytes, purpose: str, account: str) -> bytes:
    nonce = os.urandom(NONCE_BYTES)
    return nonce + _aesgcm(kek).encrypt(nonce, dek, _aad(purpose, account))


def unwrap_dek(kek: bytes, blob: bytes, purpose: str, account: str) -> bytes:
    if not isinstance(blob, (bytes, bytearray)) or len(blob) <= NONCE_BYTES:
        raise _invalid("invalid wrapped key")
    raw = bytes(blob)
    return _aesgcm(kek).decrypt(raw[:NONCE_BYTES], raw[NONCE_BYTES:], _aad(purpose, account))


def encrypt_event(dek: bytes, account: str, payload: dict) -> bytes:
    nonce = os.urandom(NONCE_BYTES)
    pt = json.dumps(payload, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    return nonce + _aesgcm(dek).encrypt(nonce, pt, _aad("event", account))


def decrypt_event(dek: bytes, account: str, blob: bytes) -> dict:
    if not isinstance(blob, (bytes, bytearray)) or len(blob) <= NONCE_BYTES:
        raise _invalid("invalid encrypted event")
    raw = bytes(blob)
    pt = _aesgcm(dek).decrypt(raw[:NONCE_BYTES], raw[NONCE_BYTES:], _aad("event", account))
    return json.loads(pt.decode("utf-8"))
