import hashlib
import hmac
import json
import marshal
import os
import secrets
import stat
from collections.abc import Callable
from contextlib import suppress
from pathlib import Path
from typing import TypeGuard

from pristine.imports.edges import FileSignature
from pristine.imports.python_statements import PythonImport
from pristine.services.outcome_cache.opening import current_cache_session

CACHE_NAME, SEAL_SEPARATOR, MARSHAL_MAGIC = "imports-v2", b"\n", b"M1\n"
ENTRY_LIMIT, STORE_LIMIT_BYTES, RACY_WINDOW_NS = 200_000, 256 * 1024 * 1024, 2_000_000_000
READ_FLAGS = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
WRITE_FLAGS = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
ENTRY_MODE, TEMP_TOKEN_BYTES, ENTRY_FIELDS, SIG_FIELDS, PY_FIELDS = 0o644, 4, 3, 5, 4
_UNSET_STAT = object()
type ScriptSpec = tuple[str, int]
type Entries = dict[str, object]


def _seal(secret: bytes, payload: bytes) -> bytes:
    return hmac.digest(secret, payload, hashlib.sha256).hex().encode()


def _read_store(path: Path) -> tuple[bytes, int]:
    with os.fdopen(os.open(path, READ_FLAGS), "rb") as handle:
        meta = os.fstat(handle.fileno())
        if not stat.S_ISREG(meta.st_mode) or meta.st_size > STORE_LIMIT_BYTES:
            return b"", 0
        return handle.read(STORE_LIMIT_BYTES), meta.st_mtime_ns - RACY_WINDOW_NS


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
        return meta if stat.S_ISREG(meta.st_mode) else None
    except OSError:
        return None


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


def decode_python_imports(raw: object) -> list[PythonImport] | None:
    if type(raw) is not list:
        return None
    out, py_cls = list[PythonImport](), PythonImport
    for item in raw:
        if type(item) is not list or len(item) != PY_FIELDS:
            return None
        line, level, mod, raw_names = item
        ok = type(line) is int and type(level) is int and type(mod) is str and type(raw_names) is list
        if not ok:
            return None
        names = tuple(name for name in raw_names if type(name) is str)
        if len(names) != len(raw_names):
            return None
        out.append(py_cls(line, level, mod, names))
    return out


def decode_script_specifiers(raw: object) -> list[ScriptSpec] | None:
    if type(raw) is not list or len(raw) & 1:
        return None
    it = iter(raw)
    out: list[ScriptSpec] = [(s, ln) for s, ln in zip(it, it, strict=True) if type(s) is str and type(ln) is int]
    return out if len(out) * 2 == len(raw) else None


def _valid_entries(doc: object) -> TypeGuard[Entries]:
    return isinstance(doc, dict) and len(doc) <= ENTRY_LIMIT and all(type(key) is str for key in doc)


def _load_entries(location: Path, secret: bytes) -> tuple[Entries, int]:
    try:
        data, cutoff_ns = _read_store(location)
        seal, sep, payload = data.partition(SEAL_SEPARATOR)
        if not sep or not hmac.compare_digest(seal, _seal(secret, payload)):
            return {}, 0
        if payload.startswith(MARSHAL_MAGIC):
            view = memoryview(payload)[len(MARSHAL_MAGIC) :]
            doc: object = marshal.loads(view, allow_code=False)  # noqa: S302 — authenticated above; code objects disabled
        else:
            doc = json.loads(payload)
    except (OSError, ValueError, EOFError, RecursionError):  # fmt: skip
        return {}, 0
    return (doc, cutoff_ns) if _valid_entries(doc) else ({}, 0)


def _valid_payload(entry: object, meta: os.stat_result, cutoff_ns: int) -> tuple[bool, object] | None:
    if cutoff_ns <= 0 or meta.st_mtime_ns >= cutoff_ns or meta.st_ctime_ns >= cutoff_ns:
        return None
    if type(entry) is not list or len(entry) != ENTRY_FIELDS:
        return None
    raw_sig, generated, payload = entry
    if type(generated) is not bool or type(raw_sig) is not list or len(raw_sig) != SIG_FIELDS:
        return None
    r0, r1, r2, r3, r4 = raw_sig
    same_types = type(r0) is int is type(r1) is type(r2) is type(r3) is type(r4)
    return (generated, payload) if same_types and (r0, r1, r2, r3, r4) == stat_signature(meta) else None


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
        self,
        path: str,
        decode: Callable[[object], list[T] | None],
        *,
        stat_result: object = _UNSET_STAT,
        need_sig: bool = True,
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
        return (valid[0], decoded), (stat_signature(meta) if need_sig else None)

    def record(
        self,
        path: str,
        before: FileSignature | None,
        read_sig: FileSignature,
        *,
        generated: bool,
        encoded: list[object],
    ) -> None:
        if before is not None and read_sig == before and (len(self._recorded) < ENTRY_LIMIT or path in self._recorded):
            self._recorded[path] = (read_sig, [list(read_sig), generated, encoded])

    def save(self) -> None:
        if not self._recorded:
            return
        kept: Entries = {
            p: e for p, (exp, e) in self._recorded.items() if (m := _regular_stat(p)) and stat_signature(m) == exp
        }
        for path, entry in self._stored.items():
            if len(kept) >= ENTRY_LIMIT:
                break
            valid = path not in kept and isinstance(entry, list) and len(entry) == ENTRY_FIELDS
            if valid and (path in self._hits or (path not in self._misses and os.path.lexists(path))):
                kept[path] = entry
        payload = MARSHAL_MAGIC + marshal.dumps(kept, allow_code=False)
        with suppress(OSError):
            _write_store(self._location, _seal(self._secret, payload) + SEAL_SEPARATOR + payload)
