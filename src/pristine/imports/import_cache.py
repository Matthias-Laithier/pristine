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

CACHE_NAME, SEAL_SEPARATOR = "imports-v1", b"\n"
ENTRY_LIMIT, STORE_LIMIT_BYTES, RACY_WINDOW_NS = 200_000, 256 * 1024 * 1024, 2_000_000_000
READ_FLAGS, WRITE_FLAGS = os.O_RDONLY | os.O_NOFOLLOW, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
ENTRY_MODE, TEMP_TOKEN_BYTES, SIG_FIELDS, PY_FIELDS, SCRIPT_FIELDS = 0o644, 4, 5, 4, 2

type ScriptSpec = tuple[str, int]
type Entries = dict[str, dict[str, object]]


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


def _decode_python_item(item: object) -> PythonImport | None:
    if not isinstance(item, list) or len(item) != PY_FIELDS:
        return None
    line, level, module, names = item
    valid = (
        type(line) is int
        and type(level) is int
        and type(module) is str
        and isinstance(names, list)
        and all(type(n) is str for n in names)
    )
    return PythonImport(line, level, module, tuple(names)) if valid else None


def decode_python_imports(raw: object) -> list[PythonImport] | None:
    if not isinstance(raw, list):
        return None
    out = [decoded for item in raw if (decoded := _decode_python_item(item)) is not None]
    return out if len(out) == len(raw) else None


def decode_script_specifiers(raw: object) -> list[ScriptSpec] | None:
    if not isinstance(raw, list):
        return None
    out: list[ScriptSpec] = [
        (spec, line)
        for item in raw
        if isinstance(item, list)
        and len(item) == SCRIPT_FIELDS
        and type(spec := item[0]) is str
        and type(line := item[1]) is int
    ]
    return out if len(out) == len(raw) else None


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
    if not isinstance(doc, dict):
        return {}, 0
    return {k: v for k, v in doc.items() if isinstance(k, str) and isinstance(v, dict)}, cutoff_ns


def _sig_matches(raw: object, sig: FileSignature) -> bool:
    return isinstance(raw, list) and len(raw) == SIG_FIELDS and tuple(raw) == sig and all(type(v) is int for v in raw)


class ImportCache:
    def __init__(self, location: Path, secret: bytes) -> None:
        self._location, self._secret = location, secret
        self._stored, self._cutoff_ns = _load_entries(location, secret)
        self._fresh: Entries = {}
        self._recorded: dict[str, FileSignature] = {}
        self._seen: set[str] = set()
        self._dirty = False

    @classmethod
    def open(cls) -> ImportCache | None:
        session = current_cache_session()
        if session is None or os.path.realpath(os.getcwd()) != os.path.realpath(session.cwd):
            return None
        opened = session.open_data_store(CACHE_NAME)
        return None if opened is None else cls(*opened)

    def lookup[T](
        self, path: str, decode: Callable[[object], list[T] | None]
    ) -> tuple[tuple[bool, list[T]] | None, FileSignature | None]:
        self._seen.add(path)
        meta = _regular_stat(path)
        if meta is None:
            return None, None
        sig, entry = _sig(meta), self._stored.get(path)
        if (
            entry is None
            or self._cutoff_ns <= 0
            or meta.st_mtime_ns >= self._cutoff_ns
            or meta.st_ctime_ns >= self._cutoff_ns
            or not _sig_matches(entry.get("s"), sig)
            or type(entry.get("g")) is not bool
        ):
            return None, sig
        decoded: list[T] | None = [] if entry["g"] else decode(entry.get("i"))
        if decoded is None:
            return None, sig
        self._fresh[path] = entry
        return (bool(entry["g"]), decoded), sig

    def record(
        self,
        path: str,
        sig_before: FileSignature | None,
        sig_read: FileSignature,
        *,
        generated: bool,
        encoded: list[list[object]],
    ) -> None:
        if sig_before is not None and sig_read == sig_before:
            self._fresh[path] = {"s": list(sig_read), "g": generated, "i": encoded}
            self._recorded[path] = sig_read
            self._dirty = True

    def save(self) -> None:
        if not self._dirty:
            return
        kept: Entries = {
            path: entry
            for path, entry in self._fresh.items()
            if (exp := self._recorded.get(path)) is None
            or ((meta := _regular_stat(path)) is not None and _sig(meta) == exp)
        }
        for path, entry in self._stored.items():
            if len(kept) >= ENTRY_LIMIT:
                break
            if path not in self._seen and os.path.lexists(path):
                kept[path] = entry
        if not kept and not self._stored:
            return
        payload = json.dumps(kept, separators=(",", ":")).encode()
        with suppress(OSError):
            _write_store(self._location, _seal(self._secret, payload) + SEAL_SEPARATOR + payload)
