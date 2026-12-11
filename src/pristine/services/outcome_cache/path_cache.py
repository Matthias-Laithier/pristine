import hmac
import os
from collections.abc import Callable, Generator, Sequence
from contextlib import contextmanager, suppress
from pathlib import Path

from pristine.checks.definitions import PathCheck
from pristine.files.path_probes import PathProbes
from pristine.files.snapshot import RepoSnapshot, repo_snapshot
from pristine.reports.findings import Finding, FindingKind
from pristine.services.git import cache_ls_files
from pristine.services.outcome_cache import files as cache_files
from pristine.services.outcome_cache.inputs import digest_of
from pristine.services.outcome_cache.opening import CacheSession
from pristine.services.outcome_cache.preload import compact, seal
from pristine.services.outcome_cache.preload import worker as preload_worker
from pristine.services.outcome_cache.store import RACY_WINDOW_NS

LIVE_PATH_CHECK_IDS = frozenset({"SAFE-12"})
PURE_PATH_CHECK_IDS = frozenset(
    {"STR-7", "STR-9", "STR-10", "STR-12", "STR-15", "STR-19", "STR-22", "TEST-2", "TEST-9"}
    | {"DEP-3", "DEP-6", "DEP-7", "DEP-8", "DEP-9", "DEP-10", "DEP-12", "DEP-13", "DEP-14", "DEP-15"}
)
STORE_NAME, ENTRY_LIMIT, ENTRY_FIELDS = "path-results-v1", 8, 4
STABLE_VERIFICATION_MESSAGE = "clone extraction could not parse JS/TS without syntax recovery"


def known_path_selectors(selectors: list[str], matches: Callable[[str, str], bool]) -> bool:
    known = PURE_PATH_CHECK_IDS | LIVE_PATH_CHECK_IDS
    return all(any(matches(check_id, selector) for check_id in known) for selector in selectors)


def selected_pure_path_checks(selectors: Sequence[str], matches: Callable[[str, str], bool]) -> tuple[str, ...]:
    if not selectors:
        return tuple(sorted(PURE_PATH_CHECK_IDS))
    return tuple(sorted(cid for cid in PURE_PATH_CHECK_IDS if any(matches(cid, s) for s in selectors)))


def path_store_target(session: CacheSession) -> tuple[Path, bytes] | None:
    if (opened := session.open_data_store(STORE_NAME)) is None:
        return None
    location, secret = opened
    return location, hmac.digest(secret, digest_of(session.fingerprint, session.cwd, STORE_NAME), "sha256")


@contextmanager
def preload_cache(
    session: CacheSession | None,
    command: tuple[str, ...],
    selectors: Sequence[str] | None,
    matches: Callable[[str, str], bool],
) -> Generator[Callable[[], None]]:
    if session is None:
        yield lambda: None
        return
    path_ids = () if selectors is None else selected_pure_path_checks(selectors, matches)
    target = path_store_target(session) if path_ids else None
    config = preload_worker.PreloadConfig(
        session.cwd,
        session.store_location(command),
        session.secret,
        None if target is None else target[0],
        None if target is None else target[1],
        path_ids,
        RACY_WINDOW_NS,
        ENTRY_LIMIT,
    )
    with preload_worker.active_preloader(preload_worker.CachePreloader(config)) as preloader:
        yield preloader.finish_speculative


def _load(location: Path, secret: bytes) -> tuple[dict[str, object], int]:
    return seal.load_path_store(location, secret, RACY_WINDOW_NS, ENTRY_LIMIT)


def _repository_key(entry: object) -> str | None:
    is_row = isinstance(entry, (list, tuple)) and len(entry) == ENTRY_FIELDS
    return entry[0] if is_row and isinstance(entry[0], str) else None


def _hit(entry: object, cutoff: int, check_ids: tuple[str, ...], snapshot: RepoSnapshot) -> list[Finding] | None:
    if not isinstance(entry, (list, tuple)) or len(entry) != ENTRY_FIELDS:
        return None
    _, recorded, probes, findings = entry
    if type(recorded) is not int or not isinstance(probes, list) or not isinstance(findings, list):
        return None
    cutoff = min(cutoff, recorded - RACY_WINDOW_NS)
    if snapshot.latest_ns >= cutoff:
        return None
    try:
        if compact.matches_probes(probes, cutoff) is not True:
            return None
        return compact.decode_path_findings(findings, frozenset(check_ids))
    except (OSError, KeyError, ValueError, TypeError):  # fmt: skip
        return None


def _save(location: Path, secret: bytes, key: str, entry: object) -> None:
    entries, _ = _load(location, secret)
    entries.pop(key, None)
    entries[key] = entry
    payload = cache_files.encode_document(dict(list(entries.items())[-ENTRY_LIMIT:]))
    limit = cache_files.STORE_LIMIT_IN_BYTES - cache_files.SEAL_LENGTH - len(cache_files.SEAL_SEPARATOR)
    if len(payload) <= limit:
        with suppress(OSError):
            sealed = seal.seal_payload(secret, payload) + cache_files.SEAL_SEPARATOR + payload
            cache_files.write_atomically(location, sealed)


def _run_and_record[T](
    runner: Callable[[Sequence[PathCheck]], tuple[T, list[Finding]]],
    checks: Sequence[PathCheck],
    files: list[str],
    cwd: str,
    check_ids: tuple[str, ...],
    snapshot: RepoSnapshot,
    probes: PathProbes,
    location: Path,
    secret: bytes,
) -> tuple[T, list[Finding]]:
    wrapped = [PathCheck(c.check_id, c.title, c.summary, _recorded_check(probes, c)) for c in checks]
    with probes.recording() as recording:
        result, findings = runner(wrapped if recording else checks)
    if not recording or any(map(_unstable_finding, findings)) or (stamps := probes.stamps()) is None:
        return result, findings
    with cache_ls_files():
        final = repo_snapshot(cwd, files, check_ids, fresh=True)
    if final is not None and final.key == snapshot.key:
        pure = [(p, ln, cid, sev.value, msg, k.value) for p, ln, cid, sev, msg, k in findings if cid in check_ids]
        _save(location, secret, snapshot.key, (snapshot.repository_key, snapshot.started_ns, stamps, pure))
    return result, findings


def _unstable_finding(finding: Finding) -> bool:
    return finding.kind is FindingKind.VERIFICATION and (
        finding.check_id not in {"STR-10", "STR-22"} or finding.message != STABLE_VERIFICATION_MESSAGE
    )


def _recorded_check(probes: PathProbes, check: PathCheck) -> Callable[[list[str]], list[Finding]]:
    return lambda files: probes.run(check.run, files, observe=check.check_id not in LIVE_PATH_CHECK_IDS)


def _reuse(location: Path, secret: bytes, snapshot: RepoSnapshot, ids: tuple[str, ...]) -> list[Finding] | None:
    preloaded = preload_worker.consume_preloaded_path(location, secret)
    entries, cutoff = _load(location, secret) if preloaded is None else preloaded
    if _repository_key(next(reversed(entries.values()), None)) != snapshot.repository_key:
        preload_worker.cancel_preloaded_probes()
        return None
    if (entry := entries.get(snapshot.key)) is None:
        preload_worker.cancel_preloaded_probes()
        return None
    if isinstance(entry, (list, tuple)) and len(entry) == ENTRY_FIELDS and type(entry[1]) is int:
        effective_cutoff = min(cutoff, entry[1] - RACY_WINDOW_NS)
        if snapshot.latest_ns >= effective_cutoff:
            preload_worker.cancel_preloaded_probes()
            return None
        if (pre := preload_worker.consume_preloaded_probes(snapshot.key, effective_cutoff, ids)) is not None:
            return pre[1] if pre[0] else None
    return _hit(entry, cutoff, ids, snapshot)


def _cached_snapshot(
    session: CacheSession, files: list[str], ids: tuple[str, ...]
) -> tuple[Path, bytes, str, RepoSnapshot] | None:
    if not ids or not PURE_PATH_CHECK_IDS.issuperset(ids) or (target := path_store_target(session)) is None:
        return None
    cwd = os.path.realpath(os.getcwd())
    return None if (snap := repo_snapshot(cwd, files, ids, fresh=False)) is None else (target[0], target[1], cwd, snap)


def run_cached_path_checks[T](
    checks: Sequence[PathCheck] | Callable[[], Sequence[PathCheck]],
    files: list[str],
    session: CacheSession | None,
    runner: Callable[[Sequence[PathCheck]], tuple[T, list[Finding]]],
    *,
    enabled: bool,
    selected: Callable[[str], bool] = bool,
    load_live: Callable[[], Sequence[PathCheck]] | None = None,
) -> tuple[T, list[Finding]]:
    def load() -> list[PathCheck]:
        available = checks if isinstance(checks, Sequence) else checks()
        return [check for check in available if selected(check.check_id)]

    if not enabled or session is None:
        return runner(load())
    ids = (c.check_id for c in checks) if isinstance(checks, Sequence) else PURE_PATH_CHECK_IDS
    check_ids = tuple(sorted(filter(selected, set(ids) - LIVE_PATH_CHECK_IDS)))
    if (cached := _cached_snapshot(session, files, check_ids)) is None:
        return runner(load())
    location, secret, cwd, snapshot = cached
    if (hit := _reuse(location, secret, snapshot, check_ids)) is not None:
        live_ids = set(filter(selected, LIVE_PATH_CHECK_IDS))
        live_checks = () if not live_ids else (load() if load_live is None else load_live())
        result, live = runner([c for c in live_checks if c.check_id in live_ids])
        return result, hit + live
    return _run_and_record(
        runner, load(), files, cwd, check_ids, snapshot, PathProbes(snapshot.paths), location, secret
    )
