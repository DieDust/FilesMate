"""Sign the update channel record with the FilesMate release publisher key."""
import argparse
import base64
import ctypes
import hashlib
import json
import os
from pathlib import Path
import re

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

ROOT = Path(__file__).resolve().parents[2]
PUBLIC = ROOT / "crates/desktop/src/updates/publisher-ed25519.pub"
MAX_NOTES = 16 * 1024
TAG = re.compile(r"v([0-9]{1,9})\.([0-9]{1,9})\.([0-9]{1,9})-test-beta\.([0-9]{8})\.polish([0-9]{1,9})")


def local_key() -> Path:
    return Path(os.environ["LOCALAPPDATA"]) / "FilesMate-Release-Publisher" / "update-ed25519-v1.dpapi"


def cryptprotect(value: bytes, *, decrypt: bool = False) -> bytes:
    """Store the Windows publisher key under the current account's DPAPI."""
    if os.name != "nt":
        raise SystemExit("Supply the release key through FILESMATE_UPDATE_SIGNING_SEED.")
    from ctypes import wintypes

    class Blob(ctypes.Structure):
        _fields_ = [("length", wintypes.DWORD), ("data", ctypes.POINTER(ctypes.c_ubyte))]

    source = (ctypes.c_ubyte * len(value)).from_buffer_copy(value)
    input_blob, output_blob = Blob(len(value), source), Blob()
    crypto = ctypes.WinDLL("crypt32", use_last_error=True)
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    function = crypto.CryptUnprotectData if decrypt else crypto.CryptProtectData
    function.argtypes = [
        ctypes.POINTER(Blob), ctypes.c_void_p, ctypes.POINTER(Blob),
        ctypes.c_void_p, ctypes.c_void_p, wintypes.DWORD, ctypes.POINTER(Blob),
    ]
    function.restype = wintypes.BOOL
    if not function(ctypes.byref(input_blob), None, None, None, None, 1, ctypes.byref(output_blob)):
        raise ctypes.WinError(ctypes.get_last_error())
    kernel.LocalFree.argtypes = [ctypes.c_void_p]
    kernel.LocalFree.restype = ctypes.c_void_p
    try:
        return ctypes.string_at(output_blob.data, output_blob.length)
    finally:
        if decrypt:
            ctypes.memset(output_blob.data, 0, output_blob.length)
        kernel.LocalFree(output_blob.data)


def init_local() -> None:
    key_path = local_key()
    if key_path.exists():
        key = Ed25519PrivateKey.from_private_bytes(cryptprotect(key_path.read_bytes(), decrypt=True))
    else:
        if PUBLIC.exists():
            raise SystemExit("Publisher public key exists. Use the matching private key.")
        key = Ed25519PrivateKey.generate()
        key_path.parent.mkdir(parents=True, exist_ok=True)
        with key_path.open("xb") as stream:
            stream.write(cryptprotect(key.private_bytes_raw()))
    public = base64.b64encode(key.public_key().public_bytes_raw()) + b"\n"
    if PUBLIC.exists():
        if PUBLIC.read_bytes().strip() != public.strip():
            raise SystemExit("The local publisher key and repository public key differ.")
    else:
        with PUBLIC.open("xb") as stream:
            stream.write(public)


def sign(tag: str, installer: Path, notes_path: Path | None, out: Path, previous: Path | None) -> None:
    match = TAG.fullmatch(tag)
    if not match:
        raise SystemExit("Only Windows test-channel release tags are supported.")
    polish = int(match[5])
    expected = rf"(FilesMate-Polish{polish}-Setup-x64|FilesMate-Rust-Polish{polish}-Upgrade-x64|FilesMate-TestBeta-Polish{polish}-SetupR[0-9]{{1,6}}-x64-Setup)\.exe"
    if not re.fullmatch(expected, installer.name):
        raise SystemExit("The Windows x64 installer name does not match its release tag.")
    asset_bytes = installer.stat().st_size
    if not 1024 <= asset_bytes <= 256 * 1024 * 1024:
        raise SystemExit("Installer size is outside the update channel limit.")
    configured_seed = os.environ.get("FILESMATE_UPDATE_SIGNING_SEED")
    seed = base64.b64decode(configured_seed, validate=True) if configured_seed else cryptprotect(
        local_key().read_bytes(), decrypt=True
    )
    key = Ed25519PrivateKey.from_private_bytes(seed)
    if key.public_key().public_bytes_raw() != base64.b64decode(PUBLIC.read_bytes().strip(), validate=True):
        raise SystemExit("The signing key does not match the FilesMate public key.")
    if previous:
        envelope = json.loads(previous.read_bytes())
        previous_payload = base64.b64decode(envelope["payload"], validate=True)
        key.public_key().verify(base64.b64decode(envelope["signature"], validate=True), previous_payload)
        old = TAG.fullmatch(json.loads(previous_payload)["tag"])
        if not old:
            raise SystemExit("The previous signed update record has an invalid release tag.")
        if tuple(map(int, match.groups())) < tuple(map(int, old.groups())):
            return
    with installer.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    notes = notes_path.read_text(encoding="utf-8-sig") if notes_path else ""
    notes = notes.encode()[:MAX_NOTES].decode(errors="ignore")
    payload = json.dumps({
        "schema": 1, "repository": "DieDust/FilesMate", "platform": "windows-x64",
        "tag": tag, "installer": installer.name, "bytes": asset_bytes, "sha256": digest, "notes": notes,
    }, ensure_ascii=False, separators=(",", ":")).encode()
    encoded = json.dumps({
        "payload": base64.b64encode(payload).decode("ascii"),
        "signature": base64.b64encode(key.sign(payload)).decode("ascii"),
    }).encode()
    if len(encoded) + 1 > 64 * 1024:
        raise SystemExit("The signed update record is too large.")
    with out.open("xb") as stream:
        stream.write(encoded + b"\n")


def main() -> None:
    parser = argparse.ArgumentParser()
    actions = parser.add_subparsers(dest="action", required=True)
    actions.add_parser("init-local")
    package = actions.add_parser("sign")
    package.add_argument("tag")
    package.add_argument("installer", type=Path)
    package.add_argument("output", type=Path)
    package.add_argument("--notes", type=Path)
    package.add_argument("--previous", type=Path)
    args = parser.parse_args()
    if args.action == "init-local":
        init_local()
    else:
        sign(args.tag, args.installer, args.notes, args.output, args.previous)


if __name__ == "__main__":
    main()
