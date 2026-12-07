import json
import os
import stat
import sys
from collections.abc import Callable, Generator
from contextlib import contextmanager
from contextvars import ContextVar
from functools import lru_cache
from pathlib import Path
from types import CodeType

from pristine.files.path_roles import CACHE_DIRECTORIES, RESULT_CACHE_DIRECTORY
from pristine.files.snapshot import MISSING, path_stamp

PROBES = frozenset(
    map(
        id,
        (
            os.stat,
            os.lstat,
            os.listdir,
            os.path.exists,
            os.path.isfile,
            os.path.isdir,
            open,
            Path.exists,
            Path.is_file,
            Path.is_dir,
            Path.read_text,
            Path.read_bytes,
            Path.open,
        ),
    )
)
LAYOUT_EXCLUDED = CACHE_DIRECTORIES | {RESULT_CACHE_DIRECTORY}
SOURCE_AREAS = ("/pristine/checks/", "/pristine/imports/", "/pristine/contract/", "/pristine/files/paths.py")
CACHE_MODULES = ("/import_cache.py", "/extraction_cache.py")
_MONITOR_IDS = (3, 4)
_ACTIVE_PROBES: ContextVar[PathProbes | None] = ContextVar("path_check_probes", default=None)

type Probe = tuple[str, bool]


def probe_stamp(path: str, *, listing: bool) -> tuple[str, int]:
    stamp, latest = path_stamp(path)
    values = _layout_entries(path) if listing and stamp != MISSING else stamp
    return json.dumps(values, separators=(",", ":")), latest


def _entry_kind(entry: os.DirEntry[str]) -> int:
    if not entry.is_symlink():
        if entry.is_dir(follow_symlinks=False):
            return stat.S_IFDIR
        return stat.S_IFREG if entry.is_file(follow_symlinks=False) else 0
    try:
        return stat.S_IFMT(entry.stat().st_mode)
    except FileNotFoundError, NotADirectoryError:
        return 0


def _layout_entries(path: str) -> list[tuple[str, int]]:
    with os.scandir(path) as entries:
        return sorted((entry.name, _entry_kind(entry)) for entry in entries if entry.name not in LAYOUT_EXCLUDED)


def _available_monitor() -> int | None:
    for tool in _MONITOR_IDS:
        try:
            sys.monitoring.use_tool_id(tool, "pristine path checks")
        except ValueError:
            continue
        return tool
    return None


@lru_cache(maxsize=4096)
def _filesystem_caller(code: CodeType) -> bool:
    source = code.co_filename
    return not source.endswith(CACHE_MODULES) and any(area in source for area in SOURCE_AREAS)


class PathProbes:
    def __init__(self, known: set[str]) -> None:
        self.known = known
        self.observed: dict[Probe, tuple[str, int]] = {}
        self.watched: set[CodeType] = set()
        self.tool: int | None = None
        self.failed = False

    def note(self, _code: CodeType, _offset: int, function: object, path: object) -> None:
        if id(function) not in PROBES or _ACTIVE_PROBES.get() is not self:
            return
        if not isinstance(path, (str, bytes, os.PathLike)):
            self.failed = True
            return
        location = os.fsdecode(path)
        if not os.path.isabs(location):
            location = os.path.join(os.getcwd(), location)
        listing = function is os.listdir
        key = location, listing
        if (location in self.known and not listing) or key in self.observed:
            return
        try:
            self.observed.setdefault(key, probe_stamp(location, listing=listing))
        except OSError, ValueError:
            self.failed = True

    def watch(self, code: CodeType, _offset: int) -> None:
        tool = self.tool
        if tool is not None and _ACTIVE_PROBES.get() is self and code not in self.watched and _filesystem_caller(code):
            self.watched.add(code)
            sys.monitoring.set_local_events(tool, code, sys.monitoring.events.CALL)

    def stamps(self) -> list[tuple[str, bool, str]] | None:
        if self.failed:
            return None
        try:
            current = {(path, listing): probe_stamp(path, listing=listing) for path, listing in self.observed}
        except OSError, ValueError:
            return None
        if self.observed != current:
            return None
        return [(path, listing, stamp) for (path, listing), (stamp, _) in sorted(self.observed.items())]

    def run[T](self, function: Callable[[list[str]], T], files: list[str], *, observe: bool) -> T:
        token = _ACTIVE_PROBES.set(self if observe else None)
        try:
            return function(files)
        except Exception:
            self.failed = True
            raise
        finally:
            _ACTIVE_PROBES.reset(token)

    @contextmanager
    def recording(self) -> Generator[bool]:
        if (tool := _available_monitor()) is None:
            yield False
            return
        self.tool = tool
        events = sys.monitoring.events
        try:
            sys.monitoring.register_callback(tool, events.CALL, self.note)
            sys.monitoring.register_callback(tool, events.PY_START, self.watch)
            sys.monitoring.set_events(tool, events.PY_START)
            yield True
        finally:
            sys.monitoring.set_events(tool, 0)
            for code in self.watched:
                sys.monitoring.set_local_events(tool, code, 0)
            sys.monitoring.register_callback(tool, events.CALL, None)
            sys.monitoring.register_callback(tool, events.PY_START, None)
            sys.monitoring.free_tool_id(tool)
            self.watched.clear()
            self.tool = None
