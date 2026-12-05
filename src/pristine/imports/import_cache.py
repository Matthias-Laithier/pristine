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
            return (
                handle.read(STORE_LIMIT_BYTES)
                if stat.S_ISREG(meta.st_mode) and meta.st_size <= STORE_LIMIT_BYTES
                else None
            )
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


def stat_signature(meta: os.stat_result) -> FileSignature:
    return (meta.st_dev, meta.st_ino, meta.st_size, meta.st_mtime_ns, meta.st_ctime_ns)


def read_with_stat(path: str) -> tuple[str, FileSignature] | None:
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            return handle.read(), stat_signature(os.fstat(handle.fileno()))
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
    out: list[ScriptSpec] = [(s, ln) for s, ln in zip(it, it, strict=True) if type(s) is str and type(ln) is int]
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


def _matches_meta(raw_sig: object, meta: os.stat_result) -> bool:
    if not isinstance(raw_sig, list) or len(raw_sig) != SIG_FIELDS:
        return False
    r0, r1, r2, r3, r4 = raw_sig
    same = (r3, r2, r4, r1, r0) == (meta.st_mtime_ns, meta.st_size, meta.st_ctime_ns, meta.st_ino, meta.st_dev)
    return bool(same) and (type(r0) is int is type(r1) is type(r2) is type(r3) is type(r4))


def _valid_payload(entry: object, meta: os.stat_result, cutoff_ns: int) -> tuple[bool, object] | None:
    if cutoff_ns <= 0 or meta.st_mtime_ns >= cutoff_ns or meta.st_ctime_ns >= cutoff_ns:
        return None
    if not isinstance(entry, list) or len(entry) != ENTRY_FIELDS:
        return None
    raw_sig, generated, payload = entry
    return (generated, payload) if type(generated) is bool and _matches_meta(raw_sig, meta) else None


class ImportCache:
    def __init__(self, location: Path, secret: bytes) -> None:
        self._location, self._secret = location, secret
        self._stored, self._cutoff_ns = _load_entries(location, secret)
        self._hits, self._misses = set[str](), set[str]()
        self._recorded: dict[str, tuple[FileSignature, list[object]]] = {}

    @classmethod
    def open(cls, name: str = CACHE_NAME) -> ImportCache | None:
        session = current_cache_session()
        if session is None or os.path.realpath(os.getcwd()) != os.path.realpath(session.cwd):
            return None
        return None if (opened := session.open_data_store(name)) is None else cls(*opened)

    def raw_hit(self, path: str, meta: os.stat_result | None) -> object | None:
        if meta is None or (valid := _valid_payload(self._stored.get(path), meta, self._cutoff_ns)) is None:
            return None
        self._hits.add(path)
        return valid[1]

    def lookup[T](
        self, path: str, decode: Callable[[object], list[T] | None], *, stat_result: object = _UNSET_STAT
    ) -> tuple[tuple[bool, list[T]] | None, FileSignature | None]:
        meta = _regular_stat(path) if stat_result is _UNSET_STAT else stat_result
        if not isinstance(meta, os.stat_result):
            self._misses.add(path)
            return None, None
        valid = _valid_payload(self._stored.get(path), meta, self._cutoff_ns)
        if valid is None or (decoded := [] if valid[0] else decode(valid[1])) is None:
            self._misses.add(path)
            return None, stat_signature(meta)
        self._hits.add(path)
        return (valid[0], decoded), stat_signature(meta)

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
            self._recorded[path] = (sig_read, [list(sig_read), generated, encoded])

    def save(self) -> None:
        if not self._recorded:
            return
        kept: Entries = {
            p: e
            for p, (exp, e) in self._recorded.items()
            if (m := _regular_stat(p)) is not None and stat_signature(m) == exp
        }
        for path, entry in self._stored.items():
            if len(kept) >= ENTRY_LIMIT:
                break
            valid = path not in kept and isinstance(entry, list) and len(entry) == ENTRY_FIELDS
            if valid and (path in self._hits or (path not in self._misses and os.path.lexists(path))):
                kept[path] = entry
        if kept or self._stored:
            payload = json.dumps(kept, separators=(",", ":")).encode()
            with suppress(OSError):
                _write_store(self._location, _seal(self._secret, payload) + SEAL_SEPARATOR + payload)
