import hashlib
import hmac
import json
import locale
import os
import sys
import time
from contextlib import suppress
from functools import cache
from importlib.util import find_spec
from pathlib import Path

from pristine.engine.read_digests import signature_of
from pristine.services.grammars import SUPPORTED_LANGUAGES, grammar_library_directory
from pristine.services.outcome_cache.files import read_limited, write_atomically

FINGERPRINT_VERSION = "toolchain-1"
PACKAGES = ("pristine", "tree_sitter", "tree_sitter_language_pack")
BYTECODE_DIRECTORY = "__pycache__"
GRAMMAR_LIBRARY_STEMS = frozenset(
    stem for language in SUPPORTED_LANGUAGES for stem in (f"libtree_sitter_{language}", f"tree_sitter_{language}")
)
MANIFEST_NAME = "toolchain-fingerprint-v1.json"
MANIFEST_SEPARATOR = b"\n"
RACY_WINDOW_NS = 2_000_000_000


class ToolchainUnavailable(Exception):
    pass


def package_directory(name: str) -> Path:
    spec = find_spec(name)
    locations = None if spec is None else spec.submodule_search_locations
    if locations is None or len(locations) == 0:
        raise ToolchainUnavailable(f"package {name} has no source directory")
    return Path(next(iter(locations)))


def package_files(directory: Path) -> list[Path]:
    files: list[Path] = []
    for base, directories, names in directory.walk():
        directories[:] = sorted(name for name in directories if name != BYTECODE_DIRECTORY)
        files.extend(base / name for name in sorted(names))
    return files


def grammar_libraries(directory: Path) -> list[Path]:
    try:
        names = sorted(os.listdir(directory))
    except OSError:
        return []
    return [directory / name for name in names if name.split(".", 1)[0] in GRAMMAR_LIBRARY_STEMS]


def file_digest(path: Path) -> bytes:
    try:
        with path.open("rb") as source:
            return hashlib.file_digest(source, "sha256").digest()
    except OSError as error:
        raise ToolchainUnavailable(f"could not read {path}: {error.strerror}") from error


def labelled(label: str, content: bytes) -> bytes:
    name = os.fsencode(label)
    return len(name).to_bytes(8, "big") + name + content


def runtime_identity() -> bytes:
    return repr((sys.version, sys.implementation.cache_tag, locale.getencoding(), sys.flags.utf8_mode)).encode()


def fingerprint_of(packages: dict[str, Path], grammars: Path, runtime: bytes) -> str:
    digest = hashlib.sha256(labelled(FINGERPRINT_VERSION, runtime))
    for package, root in packages.items():
        for path in package_files(root):
            digest.update(labelled(f"{package}/{path.relative_to(root).as_posix()}", file_digest(path)))
    digest.update(labelled("grammars", os.fsencode(grammars)))
    for path in grammar_libraries(grammars):
        digest.update(labelled(f"grammar/{path.name}", file_digest(path)))
    return digest.hexdigest()


@cache
def toolchain_fingerprint() -> str:
    return fingerprint_of({p: package_directory(p) for p in PACKAGES}, grammar_library_directory(), runtime_identity())


def _entry_stat(entry: os.DirEntry[str]) -> list[int] | None:
    try:
        return list(signature_of(entry.stat()))
    except OSError:
        return None


def _collect_dir_stats(base: str, prefix: str, stats: dict[str, list[int]], pending: list[tuple[str, str]]) -> bool:
    try:
        entries = list(os.scandir(base))
    except OSError:
        return False
    for entry in entries:
        is_dir = entry.is_dir(follow_symlinks=False)
        if is_dir and entry.name != BYTECODE_DIRECTORY:
            pending.append((entry.path, f"{prefix}/{entry.name}"))
        if is_dir:
            continue
        if (sig := _entry_stat(entry)) is None:
            return False
        stats[f"{prefix}/{entry.name}"] = sig
    return True


def _stat_manifest(packages: dict[str, Path], grammars: Path) -> dict[str, list[int]] | None:
    stats: dict[str, list[int]] = {}
    pending = [(os.fspath(root), package) for package, root in packages.items()]
    while pending:
        if not _collect_dir_stats(*pending.pop(), stats, pending):
            return None
    if not grammars.is_dir():
        return stats
    try:
        entries = [e for e in os.scandir(grammars) if e.name.split(".", 1)[0] in GRAMMAR_LIBRARY_STEMS]
    except OSError:
        return None
    for entry in entries:
        if (sig := _entry_stat(entry)) is None:
            return None
        stats[f"grammar/{entry.name}"] = sig
    return stats


def _load_manifest(path: Path, secret: bytes) -> dict[str, object] | None:
    data = read_limited(path, 16 * 1024 * 1024)
    seal, separator, payload = (b"", b"", b"") if data is None else data.partition(MANIFEST_SEPARATOR)
    if not separator or not hmac.compare_digest(seal, hmac.digest(secret, payload, hashlib.sha256).hex().encode()):
        return None
    try:
        document = json.loads(payload)
    except ValueError:
        return None
    return {k: v for k, v in document.items() if isinstance(k, str)} if isinstance(document, dict) else None


def _manifest_matches(
    document: dict[str, object], packages: dict[str, Path], runtime_text: str, grammar_cache_setting: str | None
) -> tuple[str, Path] | None:
    grammars_text, recorded_at = document.get("grammars"), document.get("recorded_at_ns")
    stored_files, fingerprint = document.get("files"), document.get("fingerprint")
    if (
        document.get("version") != FINGERPRINT_VERSION
        or document.get("runtime") != runtime_text
        or document.get("tslp_env") != grammar_cache_setting
        or document.get("packages") != {k: str(v) for k, v in packages.items()}
        or not isinstance(grammars_text, str)
        or not isinstance(recorded_at, int)
        or not isinstance(stored_files, dict)
        or not isinstance(fingerprint, str)
    ):
        return None
    grammars_path = Path(grammars_text)
    current = _stat_manifest(packages, grammars_path)
    cutoff = recorded_at - RACY_WINDOW_NS
    if current is None or current != stored_files or any(s[3] >= cutoff or s[4] >= cutoff for s in current.values()):
        return None
    return fingerprint, grammars_path


def cached_toolchain_info(
    key_directory: Path, secret: bytes, grammar_cache_setting: str | None = None
) -> tuple[str, Path]:
    packages = {package: package_directory(package) for package in PACKAGES}
    runtime = runtime_identity()
    runtime_text = runtime.decode()
    manifest_path = key_directory / MANIFEST_NAME
    document = _load_manifest(manifest_path, secret)
    hit = None if document is None else _manifest_matches(document, packages, runtime_text, grammar_cache_setting)
    if hit is not None:
        return hit
    grammars = grammar_library_directory()
    fingerprint = fingerprint_of(packages, grammars, runtime)
    if (stats := _stat_manifest(packages, grammars)) is not None:
        record = {
            "version": FINGERPRINT_VERSION,
            "runtime": runtime_text,
            "tslp_env": grammar_cache_setting,
            "packages": {name: str(root) for name, root in packages.items()},
            "grammars": str(grammars),
            "recorded_at_ns": time.time_ns(),
            "files": stats,
            "fingerprint": fingerprint,
        }
        payload = json.dumps(record, separators=(",", ":")).encode()
        seal = hmac.digest(secret, payload, hashlib.sha256).hex().encode()
        with suppress(OSError):
            write_atomically(manifest_path, seal + MANIFEST_SEPARATOR + payload)
    return fingerprint, grammars


def cached_toolchain_fingerprint(key_directory: Path, secret: bytes, grammar_cache_setting: str | None = None) -> str:
    return cached_toolchain_info(key_directory, secret, grammar_cache_setting)[0]
