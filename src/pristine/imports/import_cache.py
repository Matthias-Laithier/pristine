import hashlib
import hmac
import json
import os
import secrets
import stat
from collections.abc import Callable
from contextlib import suppress
from pathlib import Path

from pristine.imports.edges import FileSignature
from pristine.imports.python_statements import PythonImport
from pristine.services.outcome_cache import current_cache_session

CACHE_NAME, SEAL_SEPARATOR = "imports-v2", b"\n"
ENTRY_LIMIT, STORE_LIMIT_BYTES, RACY_WINDOW_NS = 200_000, 256 * 1024 * 1024, 2_000_000_000
READ_FLAGS, WRITE_FLAGS = os.O_RDONLY | os.O_NOFOLLOW, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
ENTRY_MODE, TEMP_TOKEN_BYTES, ENTRY_FIELDS, SIG_FIELDS, PY_FIELDS = 0o644, 4, 3, 5, 4
_UNSET_STAT = object()

type ScriptSpec = tuple[str, int]
type Entries = dict[str, object]


def _seal(secret: bytes, payload: bytes) -> bytes:
    return hmac.digest(secret, payload, hashlib.sha256).hex().encode()


def _read_store(path: Path) -> bytes | None:
    try:
        with os.fdopen(os.open(path, READ_FLAGS), "rb") as handle:
            meta = os.fstat(handle.fileno())
            bounded = stat.S_ISREG(meta.st_mode) and meta.st_size <= STORE_LIMIT_BYTES
            return handle.read(STORE_LIMIT_BYTES) if bounded else None
    except OSError:
        return None


def _write_store(target: Path, data: bytes) -> None:
    temp = target.with_name(f".{target.name}.{os.getpid()}.{secrets.token_hex(TEMP_TOKEN_BYTES)}.tmp")
    fd = os.open(temp, WRITE_FLAGS, ENTRY_MODE)
    try:
        with os.fdopen(fd, "wb") as output:
            output.write(data)
        os.replace(temp, target)
    except BaseException:
        with suppress(OSError):
            os.unlink(temp)
        raise


def _regular_stat(path: str) -> os.stat_result | None:
    try:
        meta = os.lstat(path)
    except OSError:
        return None
    return meta if stat.S_ISREG(meta.st_mode) else None


def _sig(meta: os.stat_result) -> FileSignature:
    return (meta.st_dev, meta.st_ino, meta.st_size, meta.st_mtime_ns, meta.st_ctime_ns)


def read_with_stat(path: str) -> tuple[str, FileSignature] | None:
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            return handle.read(), _sig(os.fstat(handle.fileno()))
    except OSError:
        return None


def encode_script_specifiers(specs: list[ScriptSpec]) -> list[object]:
    return [value for pair in specs for value in pair]


def _decode_python_item(item: object) -> PythonImport | None:
    if not isinstance(item, list) or len(item) != PY_FIELDS:
        return None
    line, level, module, raw_names = item
    if type(line) is not int or type(level) is not int or type(module) is not str or not isinstance(raw_names, list):
        return None
    names = tuple(name for name in raw_names if type(name) is str) if raw_names else ()
    return PythonImport(line, level, module, names) if len(names) == len(raw_names) else None


def decode_python_imports(raw: object) -> list[PythonImport] | None:
    if not isinstance(raw, list):
        return None
    out = [decoded for item in raw if (decoded := _decode_python_item(item)) is not None]
    return out if len(out) == len(raw) else None


def decode_script_specifiers(raw: object) -> list[ScriptSpec] | None:
    if not isinstance(raw, list) or len(raw) & 1:
        return None
    it = iter(raw)
    out: list[ScriptSpec] = [(s, n) for s, n in zip(it, it, strict=True) if type(s) is str and type(n) is int]
    return out if len(out) * 2 == len(raw) else None


def _load_entries(location: Path, secret: bytes) -> tuple[Entries, int]:
    try:
        cutoff_ns = os.lstat(location).st_mtime_ns - RACY_WINDOW_NS
    except OSError:
        return {}, 0
    data = _read_store(location)
    seal, sep, payload = (b"", b"", b"") if data is None else data.partition(SEAL_SEPARATOR)
    if not sep or not hmac.compare_digest(seal, _seal(secret, payload)):
        return {}, 0
    try:
        doc = json.loads(payload)
    except ValueError:
        return {}, 0
    return (dict[str, object](doc), cutoff_ns) if isinstance(doc, dict) else ({}, 0)


def _sig_matches(raw: object, sig: FileSignature) -> bool:
    if not isinstance(raw, list) or len(raw) != SIG_FIELDS:
        return False
    r0, r1, r2, r3, r4 = raw
    if r3 != sig[3] or r2 != sig[2] or r4 != sig[4] or r1 != sig[1] or r0 != sig[0]:
        return False
    return type(r0) is int and type(r1) is int and type(r2) is int and type(r3) is int and type(r4) is int


class ImportCache:
    def __init__(self, location: Path, secret: bytes) -> None:
        self._location, self._secret = location, secret
        self._stored, self._cutoff_ns = _load_entries(location, secret)
        self._fresh, self._recorded = dict[str, object](), dict[str, FileSignature]()
        self._seen, self._dirty = set[str](), False

    @classmethod
    def open(cls) -> ImportCache | None:
        session = current_cache_session()
        if session is None or os.path.realpath(os.getcwd()) != os.path.realpath(session.cwd):
            return None
        return None if (opened := session.open_data_store(CACHE_NAME)) is None else cls(*opened)

    def lookup[T](
        self, path: str, decode: Callable[[object], list[T] | None], *, stat_result: object = _UNSET_STAT
    ) -> tuple[tuple[bool, list[T]] | None, FileSignature | None]:
        self._seen.add(path)
        meta = _regular_stat(path) if stat_result is _UNSET_STAT else stat_result
        if not isinstance(meta, os.stat_result):
            return None, None
        sig, entry = _sig(meta), self._stored.get(path)
        if (
            not isinstance(entry, list)
            or len(entry) != ENTRY_FIELDS
            or self._cutoff_ns <= 0
            or meta.st_mtime_ns >= self._cutoff_ns
            or meta.st_ctime_ns >= self._cutoff_ns
            or type(entry[1]) is not bool
            or not _sig_matches(entry[0], sig)
        ):
            return None, sig
        if (decoded := [] if entry[1] else decode(entry[2])) is None:
            return None, sig
        self._fresh[path] = entry
        return (entry[1], decoded), sig

    def record(
        self,
        path: str,
        sig_before: FileSignature | None,
        sig_read: FileSignature,
        *,
        generated: bool,
        encoded: list[object],
    ) -> None:
        if sig_before is not None and sig_read == sig_before:
            self._fresh[path], self._recorded[path], self._dirty = [list(sig_read), generated, encoded], sig_read, True

    def save(self) -> None:
        if not self._dirty:
            return
        kept: Entries = {
            path: entry
            for path, entry in self._fresh.items()
            if (exp := self._recorded.get(path)) is None or ((m := _regular_stat(path)) is not None and _sig(m) == exp)
        }
        for path, entry in self._stored.items():
            if len(kept) >= ENTRY_LIMIT:
                break
            valid = isinstance(entry, list) and len(entry) == ENTRY_FIELDS
            if valid and path not in self._seen and os.path.lexists(path):
                kept[path] = entry
        if kept or self._stored:
            payload = json.dumps(kept, separators=(",", ":")).encode()
            with suppress(OSError):
                _write_store(self._location, _seal(self._secret, payload) + SEAL_SEPARATOR + payload)
