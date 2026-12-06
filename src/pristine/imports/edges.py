import os
from collections.abc import Callable
from dataclasses import dataclass
from typing import override

type FileSignature = tuple[int, int, int, int, int]


def _fstat_sig(fd: int) -> FileSignature:
    meta = os.fstat(fd)
    return (meta.st_dev, meta.st_ino, meta.st_size, meta.st_mtime_ns, meta.st_ctime_ns)


def _read_text_with_sig(path: str, *, capture_sig: bool) -> tuple[str, FileSignature | None]:
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            sig = _fstat_sig(handle.fileno()) if capture_sig else None
            return handle.read(), sig
    except OSError:
        return "", None


class SourceFile:
    __slots__ = ("_expected_sig", "_on_load", "_on_load_path", "_text", "path")

    def __init__(
        self,
        path: str,
        text: str | None = None,
        *,
        on_load: Callable[[str], None] | None = None,
        on_load_path: Callable[[str, str], None] | None = None,
        expected_sig: FileSignature | None = None,
    ) -> None:
        self.path = path
        self._text = text
        self._on_load = on_load
        self._on_load_path = on_load_path
        self._expected_sig = expected_sig

    @classmethod
    def lazy(
        cls,
        path: str,
        *,
        on_load: Callable[[str], None] | None = None,
        on_load_path: Callable[[str, str], None] | None = None,
        expected_sig: FileSignature | None = None,
    ) -> SourceFile:
        return cls(path, None, on_load=on_load, on_load_path=on_load_path, expected_sig=expected_sig)

    @property
    def text(self) -> str:
        if self._text is not None:
            return self._text
        callback, path_callback, expected = self._on_load, self._on_load_path, self._expected_sig
        self._on_load = None
        self._on_load_path = None
        self._expected_sig = None
        has_cb = callback is not None or path_callback is not None
        loaded, loaded_sig = _read_text_with_sig(self.path, capture_sig=has_cb and expected is not None)
        self._text = loaded
        if has_cb and (expected is None or loaded_sig == expected):
            if callback is not None:
                callback(loaded)
            if path_callback is not None:
                path_callback(self.path, loaded)
        return loaded

    @override
    def __eq__(self, other: object) -> bool:
        if not isinstance(other, SourceFile):
            return NotImplemented
        return self.path == other.path and self.text == other.text

    @override
    def __hash__(self) -> int:
        return hash((self.path, self.text))

    @override
    def __repr__(self) -> str:
        return f"SourceFile(path={self.path!r}, text={self._text!r})"


@dataclass(frozen=True, slots=True)
class ImportEdge:
    source: str
    target: str
    line: int


type ImportReader = Callable[[list[SourceFile]], list[ImportEdge]]
