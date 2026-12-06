import os
import sys
from collections.abc import Generator, Iterator
from contextlib import contextmanager
from math import ceil
from operator import itemgetter

from pristine.reports.outcomes import Outcome
from pristine.services.worker_pool import WorkerPool

WORKER_COMMAND = (sys.executable, "-m", "pristine.engine.worker")
FILES_PER_WORKER = 60
BYTES_PER_WORKER = 180_000
_SIZE = itemgetter(0)


def default_jobs() -> int:
    return max(1, (os.cpu_count() or 1) // 2)


def file_size(path: str) -> int:
    try:
        return os.stat(path).st_size
    except OSError:
        return 0


def _order_by_size(paths: list[str]) -> list[str]:
    stat = os.stat
    sized: list[tuple[int, str]] = []
    append = sized.append
    for path in paths:
        try:
            append((stat(path).st_size, path))
        except OSError:
            append((0, path))
    sized.sort(key=_SIZE, reverse=True)
    return [path for _, path in sized]


def worker_budget(file_count: int, total_bytes: int, jobs: int, command: tuple[str, ...]) -> int:
    if command != WORKER_COMMAND:
        return jobs
    needed = max(ceil(file_count / FILES_PER_WORKER), ceil(total_bytes / BYTES_PER_WORKER))
    return max(1, min(jobs, needed))


def inspect_in_workers(paths: list[str], jobs: int, command: tuple[str, ...] = WORKER_COMMAND) -> dict[str, Outcome]:
    if not paths:
        return {}
    with worker_outcomes(paths, jobs, command) as outcomes:
        return dict(outcomes)


@contextmanager
def worker_outcomes(
    paths: list[str], jobs: int, command: tuple[str, ...] = WORKER_COMMAND
) -> Generator[Iterator[tuple[str, Outcome]]]:
    if command != WORKER_COMMAND or len(paths) >= jobs * FILES_PER_WORKER:
        pool = WorkerPool(paths, jobs, command, order_paths=_order_by_size)
    else:
        sized = [(file_size(path), path) for path in paths]
        sized.sort(key=_SIZE, reverse=True)
        ordered = [path for _, path in sized]
        effective_jobs = worker_budget(len(ordered), sum(map(_SIZE, sized)), jobs, command)
        pool = WorkerPool(ordered, effective_jobs, command)
    try:
        yield pool.outcomes()
    finally:
        pool.close()
