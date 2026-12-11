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
type ContractHit = tuple[str, str, int]
type CohesionFacts = tuple[str, str]
type SingletonFacts = tuple[ScriptSpecifierRecord, ...]
SIGNATURE_FIELDS, COHESION_FIELDS, CONTRACT_FIELDS = 5, 2, 3


def cohesion_import_names(table: str, line: int, symbols: dict[str, int]) -> list[str] | None:
    needle = f"\n{line}:"
    if (start := table.find(needle)) < 0:
        return None
    start += len(needle)
    names = table[start : table.find("\n", start)]
    return [name for name in names.split(",") if name in symbols] if names else []


@dataclass(frozen=True, slots=True)
class FileRead:
    listed: bool
    digest: str
    signature: Signature | None


class MalformedOutcomeLine(ValueError):
    pass


def signature_from_record(value: object) -> Signature | None:
    if not isinstance(value, list) or len(value) != SIGNATURE_FIELDS:
        return None
    d, i, s, m, c = value
    ok = type(d) is int and type(i) is int and type(s) is int and type(m) is int and type(c) is int
    return (d, i, s, m, c) if ok else None


def decoded_signature(value: object) -> Signature | None:
    signature = signature_from_record(value)
    if signature is None and value is not None:
        raise MalformedOutcomeLine("a file read signature is not five integers")
    return signature


def decoded_read(entry: object, previous: FileRead | None = None) -> FileRead:
    listed, digest = (entry.get("listed"), entry.get("digest")) if isinstance(entry, dict) else (None, None)
    if not isinstance(entry, dict) or not isinstance(listed, bool) or not isinstance(digest, str):
        raise MalformedOutcomeLine("a file read lacks its listing flag or digest")
    signature = decoded_signature(entry.get("signature"))
    if previous is not None and (previous.listed, previous.digest, previous.signature) == (listed, digest, signature):
        return previous
    return FileRead(listed, digest, signature)


def decoded_reads(reads: object) -> dict[str, FileRead] | None:
    if reads is None:
        return None
    if not isinstance(reads, dict) or not all(isinstance(path, str) for path in reads):
        raise MalformedOutcomeLine("the file reads are not keyed by path")
    return {path: decoded_read(entry) for path, entry in reads.items()}


def decoded_cohesion(value: object) -> CohesionFacts:
    if value == "":
        return "", ""
    if isinstance(value, list) and len(value) == COHESION_FIELDS:
        cluster, imports = value
        if type(cluster) is str and type(imports) is str:
            return cluster, imports
    raise MalformedOutcomeLine("the cohesion facts are not two strings")


def decoded_contract_hits(value: object) -> tuple[ContractHit, ...]:
    if not isinstance(value, list):
        raise MalformedOutcomeLine("the contract hits are not an array")
    hits: list[ContractHit] = []
    for row in value:
        if not isinstance(row, list) or len(row) != CONTRACT_FIELDS:
            raise MalformedOutcomeLine("a contract hit does not have three fields")
        kind, literal, line = row
        if type(kind) is not str or type(literal) is not str or type(line) is not int:
            raise MalformedOutcomeLine("a contract hit has invalid field types")
        hits.append((kind, literal, line))
    return tuple(hits)


def decoded_pairs[A, B](value: object, first_type: type[A], second_type: type[B]) -> tuple[tuple[A, B], ...]:
    if not isinstance(value, list):
        raise MalformedOutcomeLine("the paired facts are not an array")
    pairs: list[tuple[A, B]] = []
    for item in value:
        if not isinstance(item, list) or len(item) != COHESION_FIELDS:
            raise MalformedOutcomeLine("a paired fact does not have two fields")
        first, second = item
        if type(first) is not first_type or type(second) is not second_type:
            raise MalformedOutcomeLine("a paired fact has invalid field types")
        pairs.append((first, second))
    return tuple(pairs)


@dataclass(frozen=True, slots=True)
class Checked:
    findings: list[Finding]
    reads: dict[str, FileRead] | None = field(default=None, compare=False)
    suppressed: int = 0
    clone_blocks: tuple[CloneBlockRecord, ...] = ()
    py_imports: tuple[PythonImportRecord, ...] = ()
    script_specs: tuple[ScriptSpecifierRecord, ...] = ()
    py_blocks: tuple[CloneBlockRecord, ...] = ()
    structural_blocks: tuple[CloneBlockRecord, ...] = ()
    singleton_facts: SingletonFacts | None = None
    cohesion_facts: CohesionFacts | None = None
    contract_hits: tuple[ContractHit, ...] | None = None
    source_signature: Signature | None = None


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


def worker_cohesion() -> Generator[tuple[str, CohesionFacts, Signature | None]]:
    for path, outcome in (pending_worker_outcomes() or {}).items():
        if isinstance(outcome, Checked) and outcome.cohesion_facts is not None:
            yield path, outcome.cohesion_facts, outcome.source_signature
