import os
from collections import defaultdict
from collections.abc import Callable

from pristine.imports.edges import FileSignature, SourceFile
from pristine.imports.import_cache import ImportCache, read_with_stat, stat_signature
from pristine.imports.python_statements import PythonImport, python_imports
from pristine.imports.repository.session import session_file_stats, session_python_imports, session_script_specifiers
from pristine.imports.script_imports.specifiers import encode_script_named_imports, script_named_at

ROW_FIELDS = 2
type SlotRow = list[str | None]


def _valid_imp(value: object) -> bool:
    return value is None or (type(value) is str and (value == "" or (value.startswith("\n") and value.endswith("\n"))))


def _decode_slots(raw: object) -> SlotRow | None:
    if not isinstance(raw, list) or len(raw) != ROW_FIELDS:
        return None
    first, second = raw
    return [first, second] if (first is None or type(first) is str) and _valid_imp(second) else None


def _fast_slot_hit(raw: object, slot: int) -> tuple[SlotRow, str] | None:
    if not isinstance(raw, list) or len(raw) != ROW_FIELDS:
        return None
    val = raw[slot]
    if type(val) is not str or (slot == 1 and not _valid_imp(val)):
        return None
    first, second = raw
    row: SlotRow = [first if type(first) is str else None, second if type(second) is str else None]
    return row, val


def _python_import_names(stmts: list[PythonImport], names_map: dict[str, int], stem: str) -> list[str] | None:
    imported: list[str] = []
    for stmt in stmts:
        matched = [name for name in stmt.names if name in names_map]
        if matched:
            imported.extend(matched)
        elif not stmt.names or stem in stmt.names:
            return None
    return imported


class ImportedSymbolReader:
    def __init__(self, sources: dict[str, SourceFile], cache: ImportCache | None) -> None:
        self.sources, self.cache, self.stats = sources, cache, session_file_stats()
        self.entries: dict[str, tuple[SlotRow, FileSignature | None]] = {}
        self.script_encoded: dict[str, str] = {}
        self.lines: dict[str, list[str]] = {}
        self.python: dict[str, dict[int, list[PythonImport]]] = {}

    def _entry_for(self, path: str, cache: ImportCache, raw: object) -> tuple[SlotRow, FileSignature | None]:
        hit, sig = cache.lookup(path, _decode_slots) if path not in self.stats else (None, None)
        if sig is None and isinstance(meta := self.stats.get(path), os.stat_result):
            sig = stat_signature(meta)
        row = _decode_slots(raw) or (hit[1] if hit is not None else [None, None])
        entry = (row, sig)
        self.entries[path] = entry
        return entry

    def _fast_lookup(self, path: str, slot: int, cache: ImportCache) -> str | None:
        raw = cache.raw_hit(path, self.stats.get(path))
        if (fast := _fast_slot_hit(raw, slot)) is not None:
            if slot == 1 or fast[1] != "":
                self.entries[path] = (fast[0], None)
            return fast[1]
        self._entry_for(path, cache, raw)
        return None

    def slot_value(self, path: str, slot: int, compute: Callable[[str], str]) -> str:
        cache = self.cache
        if cache is None:
            return compute(self.sources[path].text)
        if path not in self.entries and (hit := self._fast_lookup(path, slot, cache)) is not None:
            return hit
        row, sig = self.entries[path]
        if (val := row[slot]) is not None:
            return val
        loaded = read_with_stat(path)
        text, sig_read = loaded if loaded is not None else (self.sources[path].text, None)
        val = row[slot] = compute(text)
        if sig_read is not None:
            cache.record(path, sig, sig_read, generated=False, encoded=[row[0], row[1]])
        return val

    def script_names_at(self, path: str, line: int, names_map: dict[str, int]) -> list[str] | None:
        if self.cache is None:
            if (lines := self.lines.get(path)) is None:
                lines = self.lines[path] = self.sources[path].text.splitlines()
            return None if (names := script_named_at(lines, line)) is None else [n for n in names if n in names_map]
        if (encoded := self.script_encoded.get(path)) is None:
            encoded = self.script_encoded[path] = self.slot_value(
                path, 1, lambda text: encode_script_named_imports(text, session_script_specifiers(path))
            )
        needle = f"\n{line}:"
        if (pos := encoded.find(needle)) < 0:
            return None
        start = pos + len(needle)
        names_str = encoded[start : encoded.find("\n", start)]
        return [n for n in names_str.split(",") if n in names_map] if names_str else []

    def python_names_at(self, path: str, line: int, names_map: dict[str, int], stem: str) -> list[str] | None:
        if (grouped := self.python.get(path)) is None:
            grouped = self.python[path] = defaultdict(list)
            for stmt in session_python_imports(path) or python_imports(self.sources[path].text):
                grouped[stmt.line].append(stmt)
        return _python_import_names(grouped.get(line, []), names_map, stem)

    def names_at(self, path: str, line: int, names_map: dict[str, int], *, is_py: bool, stem: str) -> list[str] | None:
        return (
            self.python_names_at(path, line, names_map, stem) if is_py else self.script_names_at(path, line, names_map)
        )
