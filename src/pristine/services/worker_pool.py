import selectors
import subprocess
from collections import deque
from collections.abc import Iterator
from contextlib import suppress
from math import ceil
from time import monotonic

from pristine.reports.outcomes import Outcome, Unchecked
from pristine.services.worker_process import (
    LOST_FILE_REASON,
    WorkerOutputError,
    WorkerProcess,
    WorkerSendError,
)

WORKER_STARTUP_SECONDS = 60
SECONDS_PER_FILE = 10
READ_DRAIN_SECONDS = 1
UNLAUNCHABLE_WORKER_REASON = "the worker could not start"


class WorkerPool:
    def __init__(self, paths: list[str], jobs: int, command: tuple[str, ...]) -> None:
        self.pending = deque(paths)
        self.workers: set[WorkerProcess] = set()
        self.idle_workers: deque[WorkerProcess] = deque()
        self.next_expiry = float("inf")
        self.closing: list[WorkerProcess] = []
        self.selector = selectors.DefaultSelector()
        self.command = command
        self.worker_count = max(1, min(jobs, len(paths)))
        self.launch_error: OSError | None = None
        self.early_outcomes: list[tuple[str, Outcome]] = []
        try:
            self.early_outcomes.extend(self.fill())
        except BaseException:
            self.close()
            raise

    def outcomes(self) -> Iterator[tuple[str, Outcome]]:
        yield from self.early_outcomes
        self.early_outcomes.clear()
        while self.pending or self.workers:
            now = monotonic()
            if now >= self.next_expiry:
                yield from self.retire_expired_workers(now)
            if self.idle_workers or len(self.workers) < self.worker_count:
                yield from self.fill()
            self.retire_idle_workers()
            if not self.workers:
                yield from self.drain_unlaunchable_pending()
                return
            yield from self.read_ready_workers()

    def drain_unlaunchable_pending(self) -> Iterator[tuple[str, Outcome]]:
        error = self.launch_error
        reason = UNLAUNCHABLE_WORKER_REASON
        if error is not None:
            reason = f"{UNLAUNCHABLE_WORKER_REASON}: {' '.join(self.command)}: {error}"
        while self.pending:
            yield self.pending.popleft(), Unchecked(reason)

    def fill(self) -> Iterator[tuple[str, Outcome]]:
        while self.pending and len(self.workers) < self.worker_count:
            if not self.add_worker():
                self.worker_count = max(1, len(self.workers))
                break
        while self.pending and self.idle_workers:
            worker = self.idle_workers.popleft()
            path = self.pending.popleft()
            try:
                deadline = self.assignment_deadline()
                worker.assign(path, deadline)
                self.next_expiry = min(self.next_expiry, deadline)
            except WorkerSendError as error:
                self.retire_worker(worker)
                yield path, Unchecked(f"{LOST_FILE_REASON}: worker input failed: {error}")

    def add_worker(self) -> bool:
        try:
            process = subprocess.Popen(
                self.command,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
            )
        except OSError as error:
            self.launch_error = error
            return False
        worker = WorkerProcess(process, monotonic)
        if process.stdin is None or worker.stdout_fd is None:
            self.launch_error = OSError("the worker pipes were not opened")
            worker.close()
            return False
        try:
            self.selector.register(worker.stdout_fd, selectors.EVENT_READ, worker)
        except OSError as error:
            self.launch_error = error
            worker.close()
            return False
        self.workers.add(worker)
        self.idle_workers.append(worker)
        return True

    def retire_expired_workers(self, now: float) -> Iterator[tuple[str, Outcome]]:
        self.next_expiry = float("inf")
        for worker in list(self.workers):
            if worker.active_path is None:
                continue
            if now < worker.deadline:
                self.next_expiry = min(self.next_expiry, worker.deadline)
                continue
            yield from self.read_worker(worker, now + READ_DRAIN_SECONDS)
            path = worker.take_active_path()
            if path is None or worker not in self.workers:
                continue
            self.retire_worker(worker)
            yield path, Unchecked(LOST_FILE_REASON)

    def read_ready_workers(self) -> Iterator[tuple[str, Outcome]]:
        completed: list[tuple[str, Outcome]] = []
        for key, _ in self.selector.select(timeout=1):
            completed.extend(self.read_worker(key.data, monotonic() + READ_DRAIN_SECONDS))
        if self.pending and self.idle_workers:
            completed.extend(self.fill())
        yield from completed

    def read_worker(self, worker: WorkerProcess, read_deadline: float) -> Iterator[tuple[str, Outcome]]:
        path = worker.active_path
        try:
            outcome = worker.read_outcome(read_deadline)
        except WorkerOutputError as error:
            self.retire_worker(worker)
            if path is not None:
                yield path, Unchecked(str(error))
            return
        if outcome is not None:
            self.idle_workers.append(worker)
            yield outcome
            return
        if worker.reached_eof:
            reason = worker.exit_failure_reason()
            self.retire_worker(worker)
            if path is not None:
                yield path, Unchecked(reason)

    def _unregister(self, worker: WorkerProcess) -> None:
        stdout = worker.stdout_fd
        if stdout is not None:
            with suppress(KeyError, OSError, ValueError):
                self.selector.unregister(stdout)
        self.workers.discard(worker)

    def retire_idle_workers(self) -> None:
        if self.pending:
            return
        while self.idle_workers:
            worker = self.idle_workers.popleft()
            self._unregister(worker)
            worker.close_input()
            self.closing.append(worker)

    def assignment_deadline(self) -> float:
        return monotonic() + WORKER_STARTUP_SECONDS + SECONDS_PER_FILE * ceil(len(self.pending) / self.worker_count)

    def retire_worker(self, worker: WorkerProcess) -> None:
        self._unregister(worker)
        self.launch_error = None
        worker.close()

    def close(self) -> None:
        for worker in (*self.workers, *self.closing):
            worker.close()
        self.workers.clear()
        self.idle_workers.clear()
        self.closing.clear()
        self.selector.close()
