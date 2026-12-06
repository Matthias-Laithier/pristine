from collections.abc import Callable, Generator
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass, field
from threading import Event

from pristine.reports.findings import Finding

type Signature = tuple[int, int, int, int, int]
type CloneBlockRecord = tuple[int, str]
type PythonImportRecord = tuple[int, int, str, tuple[str, ...]]
type ScriptSpecifierRecord = tuple[str, int]


@dataclass(frozen=True, slots=True)
class FileRead:
    listed: bool
    digest: str
    signature: Signature | None


@dataclass(frozen=True, slots=True)
class Checked:
    findings: list[Finding]
    reads: dict[str, FileRead] | None = field(default=None, compare=False)
    suppressed: int = 0
    clone_blocks: tuple[CloneBlockRecord, ...] = ()
    py_imports: tuple[PythonImportRecord, ...] = ()
    script_specs: tuple[ScriptSpecifierRecord, ...] = ()
    py_blocks: tuple[CloneBlockRecord, ...] = ()


@dataclass(frozen=True, slots=True)
class Unchecked:
    reason: str


@dataclass(frozen=True, slots=True)
class Unsupported:
    reason: str


@dataclass(frozen=True, slots=True)
class Skipped:
    reason: str


type Outcome = Checked | Unchecked | Unsupported | Skipped


@dataclass(slots=True)
class _PendingWorkerOutcomes:
    ready: Event = field(default_factory=Event)
    outcomes: dict[str, Outcome] | None = None

    def publish(self, fresh_outcomes: dict[str, Outcome]) -> None:
        self.outcomes = fresh_outcomes
        self.ready.set()

    def wait(self) -> dict[str, Outcome] | None:
        self.ready.wait()
        return self.outcomes


_WORKER_OUTCOMES: ContextVar[_PendingWorkerOutcomes | None] = ContextVar("_WORKER_OUTCOMES", default=None)


@contextmanager
def worker_facts_session() -> Generator[Callable[[dict[str, Outcome]], None]]:
    pending = _PendingWorkerOutcomes()
    token = _WORKER_OUTCOMES.set(pending)
    try:
        yield pending.publish
    finally:
        pending.ready.set()
        _WORKER_OUTCOMES.reset(token)


def pending_worker_outcomes() -> dict[str, Outcome] | None:
    pending = _WORKER_OUTCOMES.get()
    return None if pending is None else pending.wait()
