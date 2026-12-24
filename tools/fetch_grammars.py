from __future__ import annotations

import hashlib
import http.client
import io
import shutil
import sys
import tarfile
import tempfile
from dataclasses import dataclass
from pathlib import Path

from tools.paths import TS_VENDOR_ROOT

CRATES_HOST = "static.crates.io"
USER_AGENT = "pristine-fetch-grammars/1.0"
DOWNLOAD_TIMEOUT_SECONDS = 30
MAX_ARCHIVE_BYTES = 16 * 1024 * 1024
MAX_MEMBER_BYTES = 32 * 1024 * 1024
HTTP_OK = 200
STAMP_FILENAME = ".stamp"

REQUIRED_FILES: tuple[str, ...] = (
    "core/include/tree_sitter/api.h",
    "core/src/lib.c",
    "python/src/parser.c",
    "python/src/scanner.c",
    "javascript/src/parser.c",
    "javascript/src/scanner.c",
    "typescript/common/scanner.h",
    "typescript/typescript/src/parser.c",
    "typescript/typescript/src/scanner.c",
    "typescript/tsx/src/parser.c",
    "typescript/tsx/src/scanner.c",
    "rust/src/parser.c",
    "rust/src/scanner.c",
)


@dataclass(frozen=True)
class GrammarPin:
    crate: str
    version: str
    sha256: str
    dest_dir: str
    prefixes: tuple[str, ...]


GRAMMAR_PINS: tuple[GrammarPin, ...] = (
    GrammarPin(
        crate="tree-sitter",
        version="0.27.3",
        sha256="8221f172d73e6d0f86fda99359d832340b3d96fa9e7a16893dd3dba485621efc",
        dest_dir="core",
        prefixes=("include/", "src/", "LICENSE"),
    ),
    GrammarPin(
        crate="tree-sitter-python",
        version="0.25.0",
        sha256="6bf85fd39652e740bf60f46f4cda9492c3a9ad75880575bf14960f775cb74a1c",
        dest_dir="python",
        prefixes=("src/", "LICENSE"),
    ),
    GrammarPin(
        crate="tree-sitter-javascript",
        version="0.25.0",
        sha256="68204f2abc0627a90bdf06e605f5c470aa26fdcb2081ea553a04bdad756693f5",
        dest_dir="javascript",
        prefixes=("src/", "LICENSE"),
    ),
    GrammarPin(
        crate="tree-sitter-typescript",
        version="0.23.2",
        sha256="6c5f76ed8d947a75cc446d5fccd8b602ebf0cde64ccf2ffa434d873d7a575eff",
        dest_dir="typescript",
        prefixes=("common/", "typescript/src/", "tsx/src/", "LICENSE"),
    ),
    GrammarPin(
        crate="tree-sitter-rust",
        version="0.24.2",
        sha256="439e577dbe07423ec2582ac62c7531120dbfccfa6e5f92406f93dd271a120e45",
        dest_dir="rust",
        prefixes=("src/", "LICENSE"),
    ),
)


def manifest_digest() -> str:
    payload = "\n".join(f"{pin.crate}@{pin.version}:{pin.sha256}" for pin in GRAMMAR_PINS)
    return hashlib.sha256(payload.encode("utf-8")).hexdigest()


def is_vendor_ready(vendor_root: Path) -> bool:
    stamp_path = vendor_root / STAMP_FILENAME
    if not stamp_path.is_file() or stamp_path.read_text(encoding="utf-8").strip() != manifest_digest():
        return False
    return all((vendor_root / rel).is_file() for rel in REQUIRED_FILES)


def download_verified_crate(pin: GrammarPin) -> bytes:
    path = f"/crates/{pin.crate}/{pin.crate}-{pin.version}.crate"
    conn = http.client.HTTPSConnection(CRATES_HOST, timeout=DOWNLOAD_TIMEOUT_SECONDS)
    try:
        conn.request("GET", path, headers={"User-Agent": USER_AGENT})
        resp = conn.getresponse()
        if resp.status != HTTP_OK:
            raise RuntimeError(f"failed to fetch {pin.crate} {pin.version}: HTTP {resp.status}")
        data = resp.read(MAX_ARCHIVE_BYTES + 1)
    finally:
        conn.close()
    if len(data) > MAX_ARCHIVE_BYTES:
        raise RuntimeError(f"{pin.crate} {pin.version} exceeded max archive size ({MAX_ARCHIVE_BYTES} bytes)")
    got = hashlib.sha256(data).hexdigest()
    if got != pin.sha256:
        raise RuntimeError(f"SHA-256 mismatch for {pin.crate} {pin.version}: expected {pin.sha256}, got {got}")
    return data


def safe_relative_member(name: str, expected_root: str, prefixes: tuple[str, ...]) -> Path | None:
    prefix = f"{expected_root}/"
    if not name.startswith(prefix):
        return None
    rel = name[len(prefix) :]
    if not any(rel == allowed or rel.startswith(allowed) for allowed in prefixes):
        return None
    rel_path = Path(rel)
    if rel_path.is_absolute() or ".." in rel_path.parts:
        raise RuntimeError(f"unsafe archive member path: {name}")
    return rel_path


def extract_member(
    tf: tarfile.TarFile, member: tarfile.TarInfo, expected_root: str, pin: GrammarPin, dest_root: Path
) -> None:
    if not member.isfile():
        return
    rel_path = safe_relative_member(member.name, expected_root, pin.prefixes)
    if rel_path is None:
        return
    if member.size > MAX_MEMBER_BYTES:
        raise RuntimeError(f"archive member too large: {member.name} ({member.size} bytes)")
    handle = tf.extractfile(member)
    if handle is None:
        return
    target = dest_root / rel_path
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(handle.read())


def extract_pin(pin: GrammarPin, archive_bytes: bytes, stage_root: Path) -> None:
    expected_root = f"{pin.crate}-{pin.version}"
    dest_root = stage_root / pin.dest_dir
    dest_root.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(archive_bytes), mode="r:gz") as tf:
        for member in tf.getmembers():
            extract_member(tf, member, expected_root, pin, dest_root)


def verify_staged_files(stage_dir: Path) -> None:
    for rel in REQUIRED_FILES:
        if not (stage_dir / rel).is_file():
            raise RuntimeError(f"missing expected grammar file after extraction: {rel}")


def populate_vendor(vendor_root: Path) -> None:
    vendor_root.parent.mkdir(parents=True, exist_ok=True)
    stage_dir = Path(tempfile.mkdtemp(prefix=".ts-vendor-stage-", dir=vendor_root.parent))
    try:
        for pin in GRAMMAR_PINS:
            extract_pin(pin, download_verified_crate(pin), stage_dir)
        verify_staged_files(stage_dir)
        (stage_dir / STAMP_FILENAME).write_text(f"{manifest_digest()}\n", encoding="utf-8")
        if vendor_root.exists():
            shutil.rmtree(vendor_root)
        stage_dir.rename(vendor_root)
    except Exception:
        if stage_dir.exists():
            shutil.rmtree(stage_dir)
        raise


def main() -> int:
    check_only = "--check" in sys.argv[1:]
    if is_vendor_ready(TS_VENDOR_ROOT):
        return 0
    if check_only:
        sys.stderr.write("Tree-sitter grammars are missing or stale; run `make install` or `make grammars`\n")
        return 1
    populate_vendor(TS_VENDOR_ROOT)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
