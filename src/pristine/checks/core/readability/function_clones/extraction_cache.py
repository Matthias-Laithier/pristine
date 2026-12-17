import hmac
import json
import os
import stat
from collections.abc import Callable
from contextlib import suppress
from pathlib import Path
from tempfile import mkstemp

from pristine.imports.edges import SourceFile
from pristine.imports.import_cache import stat_signature
from pristine.imports.repository.session import StatMap
from pristine.reports.outcomes import Signature
from pristine.services.outcome_cache.opening import current_cache_session

READ_FLAGS = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
SEAL_SEPARATOR = b"\n"
ENTRY_LIMIT, STORE_LIMIT_IN_BYTES, RACY_WINDOW_NS = 200_000, 256 * 1024 * 1024, 2_000_000_000
GRAPH_FIELDS = 2
INVALID_CACHE = (OSError, ValueError, RecursionError)

type SymbolGraph = tuple[set[str], dict[str, set[str]]]


def _decode_graph(entry: list[object]) -> SymbolGraph | None:
    public, adjacent = entry if len(entry) == GRAPH_FIELDS else (None, None)
    if not isinstance(public, list) or not isinstance(adjacent, dict):
        return None
    names: set[str] = {name for name in public if isinstance(name, str)}
    neighbors: dict[str, set[str]] = {
        name: set(refs)
        for name, refs in adjacent.items()
        if isinstance(name, str) and isinstance(refs, list) and all(isinstance(ref, str) for ref in refs)
    }
    return (names, neighbors) if len(names) == len(public) and len(neighbors) == len(adjacent) else None


def _encode_graph(graph: SymbolGraph) -> tuple[object, ...]:
    public, neighbors = graph
    return sorted(public), {name: sorted(refs) for name, refs in neighbors.items()}


def _open_regular(path: str | Path) -> int:
    fd = os.open(path, READ_FLAGS)
    try:
        if stat.S_ISREG(os.fstat(fd).st_mode):
            return fd
    except OSError:
        os.close(fd)
        raise
    os.close(fd)
    raise OSError("cache input is not a regular file")


def _regular_signature(path: str) -> Signature | None:
    try:
        meta = os.lstat(path)
    except OSError:
        return None
    return stat_signature(meta) if stat.S_ISREG(meta.st_mode) else None


def read_stable_text(path: str, expected: Signature | None) -> str | None:
    if expected is None:
        return None
    try:
        with os.fdopen(_open_regular(path), encoding="utf-8", errors="replace") as source:
            text = source.read() if stat_signature(os.fstat(source.fileno())) == expected else None
            return text if stat_signature(os.fstat(source.fileno())) == expected else None
    except OSError:
        return None


def _read_store(location: Path) -> tuple[bytes, int]:
    with os.fdopen(_open_regular(location), "rb") as source:
        meta = os.fstat(source.fileno())
        data = source.read(STORE_LIMIT_IN_BYTES) if meta.st_size <= STORE_LIMIT_IN_BYTES else b""
    return data, meta.st_mtime_ns - RACY_WINDOW_NS


def _read_header(path: str, sig: Signature, size: int) -> bytes | None:
    try:
        with os.fdopen(_open_regular(path), "rb") as source:
            header = source.read(size) if stat_signature(os.fstat(source.fileno())) == sig else None
            return header if stat_signature(os.fstat(source.fileno())) == sig else None
    except OSError:
        return None


class ExtractionCache:
    def __init__(self, location: Path, secret: bytes, stats: StatMap) -> None:
        self._location = location
        self._secret = secret
        self._stats = stats
        self._entries, self._cutoff = self._load()
        self._fresh: dict[str, tuple[Signature, list[object]]] = {}

    @classmethod
    def open(cls, name: str, stats: StatMap | None = None) -> ExtractionCache | None:
        session = current_cache_session()
        if session is None or session.cwd != os.getcwd():
            return None
        opened = session.open_data_store(name)
        return None if opened is None else cls(*opened, {} if stats is None else stats)

    def _seal(self, payload: bytes) -> bytes:
        named_payload = self._location.name.encode() + SEAL_SEPARATOR + payload
        return hmac.digest(self._secret, named_payload, "sha256").hex().encode()

    def _load(self) -> tuple[dict[str, object], int]:
        try:
            data, cutoff = _read_store(self._location)
            seal, separator, payload = data.partition(SEAL_SEPARATOR)
            if not separator or not hmac.compare_digest(seal, self._seal(payload)):
                return {}, 0
            entries: object = json.loads(payload)
            return dict[str, object](entries) if isinstance(entries, dict) else {}, cutoff
        except INVALID_CACHE:
            return {}, 0

    def lookup[T](self, path: str, decode: Callable[[list[object]], T | None]) -> tuple[T | None, Signature | None]:
        meta = self._stats.get(path)
        sig = stat_signature(meta) if meta is not None else _regular_signature(path)
        entry = self._entries.get(path)
        if (
            sig is not None
            and sig[3] < self._cutoff
            and sig[4] < self._cutoff
            and isinstance(entry, list)
            and entry
            and entry[0] == list(sig)
        ):
            return decode(entry[1:]), sig
        return None, sig

    def record(self, path: str, signature: Signature, *data: object) -> None:
        self._fresh[path] = signature, [list(signature), *data]

    def extract[T](
        self,
        path: str,
        decode: Callable[[list[object]], T | None],
        compute: Callable[[str], T],
        encode: Callable[[T], tuple[object, ...]],
        fallback: Callable[[], str],
    ) -> T:
        hit, sig = self.lookup(path, decode)
        if hit is not None:
            return hit
        text = read_stable_text(path, sig)
        result = compute(fallback() if text is None else text)
        if sig is not None and text is not None:
            self.record(path, sig, *encode(result))
        return result

    def symbol_graph(self, source: SourceFile, compute: Callable[[str], SymbolGraph]) -> SymbolGraph:
        return self.extract(source.path, _decode_graph, compute, _encode_graph, lambda: source.text)

    def header_flag(
        self, path: str, size: int, compute: Callable[[str], bool], fallback: Callable[[str], bool]
    ) -> bool:
        hit, sig = self.lookup(path, lambda row: row[0] if len(row) == 1 and isinstance(row[0], bool) else None)
        if hit is not None:
            return hit
        if sig is None or (header := _read_header(path, sig, size)) is None:
            return fallback(path)
        result = compute(header.decode(errors="replace"))
        self.record(path, sig, result)
        return result

    def save(self) -> None:
        if not self._fresh:
            return
        entries: dict[str, object] = {
            path: value for path, (sig, value) in self._fresh.items() if _regular_signature(path) == sig
        }
        if not entries:
            return
        for path, value in self._entries.items():
            if len(entries) >= ENTRY_LIMIT:
                break
            if path not in self._fresh:
                entries[path] = value
        payload = json.dumps(entries, separators=(",", ":")).encode()
        seal = self._seal(payload)
        if len(seal) + len(SEAL_SEPARATOR) + len(payload) <= STORE_LIMIT_IN_BYTES:
            with suppress(OSError):
                self._write(seal + SEAL_SEPARATOR + payload)

    def _write(self, data: bytes) -> None:
        descriptor, name = mkstemp(dir=self._location.parent, suffix=".tmp")
        try:
            with os.fdopen(descriptor, "wb") as temp:
                temp.write(data)
            os.replace(name, self._location)
        finally:
            with suppress(FileNotFoundError):
                os.unlink(name)
