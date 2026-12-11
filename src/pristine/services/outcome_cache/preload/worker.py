import hmac
from collections.abc import Generator
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass
from pathlib import Path
from threading import Event, Thread

from pristine.reports.findings import Finding
from pristine.services.outcome_cache.preload import compact, seal

PATH_ENTRY_FIELDS, PREDECODE_CHECK_MASK = 4, 0x3F

type PreloadedOutcome = tuple[
    dict[str, object], list[object], int, str, dict[str, compact.PredecodedOutcome], dict[str, list[Finding]]
]
type PreloadedPath = tuple[dict[str, object], int]
type PreloadedProbes = tuple[bool, list[Finding] | None]


@dataclass(frozen=True, slots=True)
class PreloadConfig:
    cwd: str
    outcome_location: Path | None
    outcome_secret: bytes
    path_location: Path | None
    path_secret: bytes | None
    path_check_ids: tuple[str, ...]
    racy_window_ns: int
    path_entry_limit: int


def _store_predecoded(
    path: str,
    entry: object,
    prefix: str,
    outcomes: dict[str, compact.PredecodedOutcome],
    cf: dict[str, list[Finding]],
) -> None:
    if not seal.is_dict(entry):
        return
    pre_outcome, findings = compact.predecode_entry(path, entry, prefix)
    if pre_outcome is not None:
        outcomes[path] = pre_outcome
    elif findings is not None:
        cf[path] = findings


class CachePreloader:
    def __init__(self, config: PreloadConfig) -> None:
        self._config, self._prefix = config, config.cwd.rstrip("/") + "/"
        self._path_ready, self._outcome_ready, self._probes_ready, self._cf_done = Event(), Event(), Event(), Event()
        self._stop_probes, self._stop_cf = Event(), Event()
        self._path_store: PreloadedPath | None = None
        self._outcome_store: tuple[dict[str, object], list[object], int] | None = None
        self._probes_result: tuple[str, int, tuple[str, ...], bool, list[Finding] | None] | None = None
        self._predecoded_outcomes: dict[str, compact.PredecodedOutcome] = {}
        self._predecoded_cf: dict[str, list[Finding]] = {}
        self._consumed = [False, False, False]
        self._thread = Thread(target=self._run, name="pristine-cache-preload", daemon=True)
        self._thread.start()

    def _run(self) -> None:
        cfg = self._config
        try:
            if cfg.path_location is not None and cfg.path_secret is not None and cfg.path_check_ids:
                self._path_store = seal.load_path_store(
                    cfg.path_location, cfg.path_secret, cfg.racy_window_ns, cfg.path_entry_limit
                )
            self._path_ready.set()
            if cfg.outcome_location is not None:
                self._outcome_store = seal.load_outcome_store(
                    cfg.outcome_location, cfg.outcome_secret, cfg.racy_window_ns
                )
            self._outcome_ready.set()
            self._verify_path_probes()
            self._predecode_outcomes()
        finally:
            for event in (self._path_ready, self._outcome_ready, self._probes_ready, self._cf_done):
                event.set()

    def _verify_path_probes(self) -> None:
        if self._path_store is not None and not self._stop_probes.is_set() and self._path_store[0]:
            entry_key, entry = next(reversed(self._path_store[0].items()))
            self._probes_result = self._check_latest_entry(entry_key, entry, self._path_store[1])
        self._probes_ready.set()

    def _check_latest_entry(
        self, entry_key: str, entry: object, cutoff: int
    ) -> tuple[str, int, tuple[str, ...], bool, list[Finding] | None] | None:
        if not isinstance(entry, (list, tuple)) or len(entry) != PATH_ENTRY_FIELDS:
            return None
        _, recorded, probes, findings = entry
        if type(recorded) is not int or not isinstance(probes, list) or not isinstance(findings, list):
            return None
        effective_cutoff = min(cutoff, recorded - self._config.racy_window_ns)
        if effective_cutoff <= 0:
            return None
        try:
            matched = compact.matches_probes(probes, effective_cutoff, self._stop_probes)
        except OSError:
            matched = False
        if matched is None:
            return None
        decoded = self._decode_findings(findings) if matched else None
        return entry_key, effective_cutoff, self._config.path_check_ids, matched, decoded

    def _decode_findings(self, findings: list[object]) -> list[Finding] | None:
        try:
            return compact.decode_path_findings(findings, frozenset(self._config.path_check_ids))
        except (KeyError, ValueError, TypeError):  # fmt: skip
            return None

    def _predecode_outcomes(self) -> None:
        if self._outcome_store is None or self._stop_cf.is_set():
            self._cf_done.set()
            return
        stored, stop, prefix = self._outcome_store[0], self._stop_cf, self._prefix
        outcomes, cf = self._predecoded_outcomes, self._predecoded_cf
        for index, (path, entry) in enumerate(stored.items()):
            if (index & PREDECODE_CHECK_MASK) == 0 and stop.is_set():
                break
            _store_predecoded(path, entry, prefix, outcomes, cf)
        self._cf_done.set()

    def finish_speculative(self) -> None:
        self._stop_cf.set()

    def cancel_probes(self) -> None:
        self._stop_probes.set()

    def consume_path(self, location: Path, secret: bytes) -> PreloadedPath | None:
        cfg = self._config
        matched = cfg.path_secret is not None and hmac.compare_digest(secret, cfg.path_secret)
        if self._consumed[0] or location != cfg.path_location or not matched:
            return None
        self._consumed[0] = True
        self._path_ready.wait()
        return self._path_store

    def consume_probes(self, entry_key: str, cutoff: int, check_ids: tuple[str, ...]) -> PreloadedProbes | None:
        if self._consumed[1]:
            return None
        self._consumed[1] = True
        self._probes_ready.wait()
        result = self._probes_result
        return None if result is None or result[:3] != (entry_key, cutoff, check_ids) else (result[3], result[4])

    def consume_outcome(self, location: Path, secret: bytes) -> PreloadedOutcome | None:
        cfg = self._config
        if self._consumed[2] or location != cfg.outcome_location or not hmac.compare_digest(secret, cfg.outcome_secret):
            return None
        self._consumed[2] = True
        self._stop_probes.set()
        self._stop_cf.set()
        self._outcome_ready.wait()
        self._cf_done.wait()
        if self._outcome_store is None:
            return None
        entries, rows, cutoff_ns = self._outcome_store
        return entries, rows, cutoff_ns, self._prefix, self._predecoded_outcomes, self._predecoded_cf

    def close(self) -> None:
        self._stop_probes.set()
        self._stop_cf.set()
        self._thread.join()


_ACTIVE_PRELOAD: ContextVar[CachePreloader | None] = ContextVar("_ACTIVE_PRELOAD", default=None)


@contextmanager
def active_preloader(preloader: CachePreloader) -> Generator[CachePreloader]:
    token = _ACTIVE_PRELOAD.set(preloader)
    try:
        yield preloader
    finally:
        try:
            preloader.close()
        finally:
            _ACTIVE_PRELOAD.reset(token)


def consume_preloaded_outcome(location: Path, secret: bytes) -> PreloadedOutcome | None:
    return None if (p := _ACTIVE_PRELOAD.get()) is None else p.consume_outcome(location, secret)


def consume_preloaded_path(location: Path, secret: bytes) -> PreloadedPath | None:
    return None if (p := _ACTIVE_PRELOAD.get()) is None else p.consume_path(location, secret)


def consume_preloaded_probes(entry_key: str, cutoff: int, check_ids: tuple[str, ...]) -> PreloadedProbes | None:
    return None if (p := _ACTIVE_PRELOAD.get()) is None else p.consume_probes(entry_key, cutoff, check_ids)


def cancel_preloaded_probes() -> None:
    preloader = _ACTIVE_PRELOAD.get()
    if preloader is not None:
        preloader.cancel_probes()
