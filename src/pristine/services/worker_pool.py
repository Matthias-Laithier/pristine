import selectors
import subprocess
from collections import deque
from collections.abc import Callable, Iterator
from contextlib import suppress
from time import monotonic

from pristine.reports.outcomes import Outcome, Unchecked
from pristine.services.worker_process import LOST_FILE_REASON, WorkerOutputError, WorkerProcess, WorkerSendError
from pristine.services.worker_process import decode_outcome_line as _decode

WORKER_STARTUP_SECONDS, SECONDS_PER_FILE, READ_DRAIN_SECONDS = 60, 10, 1
UNLAUNCHABLE_WORKER_REASON = "the worker could not start"
type PathOutcome = tuple[str, Outcome]
type OrderPaths = Callable[[list[str]], list[str]] | None
type DecodedTask = tuple[WorkerProcess, str, bytes, str | None, PathOutcome | None]


class WorkerPool:
    def __init__(
        self, paths: list[str], jobs: int, command: tuple[str, ...], *, order_paths: OrderPaths = None
    ) -> None:
        self.pending, self.workers = deque[str](), set[WorkerProcess]()
        self.idle_workers, self.closing = deque[WorkerProcess](), list[WorkerProcess]()
        self.selector, self.command = selectors.DefaultSelector(), command
        self.worker_count, self.next_expiry = max(1, min(jobs, len(paths))), float("inf")
        self.launch_error: OSError | None = None
        self.early_outcomes: list[PathOutcome] = []
        try:
            if paths:
                self._spawn_workers()
            self.pending = deque(order_paths(paths) if order_paths is not None else paths)
            self.early_outcomes.extend(self._assign_idle())
        except BaseException:
            self.close()
            raise

    def outcomes(self) -> Iterator[tuple[str, Outcome]]:
        yield from self.early_outcomes
        self.early_outcomes.clear()
        while self.pending or self.workers:
            if (now := monotonic()) >= self.next_expiry:
                yield from self.retire_expired_workers(now)
            if self.pending and len(self.workers) < self.worker_count:
                self._spawn_workers()
            if self.pending and self.idle_workers:
                yield from self._assign_idle()
            if not self.pending and self.idle_workers:
                self.retire_idle_workers()
            if not self.workers:
                yield from self._drain_unlaunchable()
                return
            yield from self.read_ready_workers()

    def _drain_unlaunchable(self) -> Iterator[tuple[str, Outcome]]:
        suffix = "" if self.launch_error is None else f": {' '.join(self.command)}: {self.launch_error}"
        reason = UNLAUNCHABLE_WORKER_REASON + suffix
        while self.pending:
            yield self.pending.popleft(), Unchecked(reason)

    def _spawn_workers(self) -> None:
        while len(self.workers) < self.worker_count:
            if not self.add_worker():
                self.worker_count = max(1, len(self.workers))
                return

    def _assign_idle(self) -> Iterator[tuple[str, Outcome]]:
        while self.pending and self.idle_workers:
            worker, path = self.idle_workers.popleft(), self.pending.popleft()
            try:
                deadline = self._deadline_at(monotonic())
                worker.assign(path, deadline)
                self.next_expiry = min(self.next_expiry, deadline)
            except WorkerSendError as error:
                self.retire_worker(worker)
                yield path, Unchecked(f"{LOST_FILE_REASON}: worker input failed: {error}")

    def add_worker(self) -> bool:
        worker: WorkerProcess | None = None
        try:
            proc = subprocess.Popen(
                self.command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, bufsize=0
            )
            worker = WorkerProcess(proc, monotonic)
            if worker.stdin_fd is None or worker.stdout_fd is None:
                raise OSError("the worker pipes were not opened")
            self.selector.register(worker.stdout_fd, selectors.EVENT_READ, worker)
        except OSError as error:
            self.launch_error = error
            if worker is not None:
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
            extra: list[tuple[str, Outcome]] = []
            if (received := self._read_ready_line(worker, now + READ_DRAIN_SECONDS, extra)) is not None:
                yield self._decode_task((worker, received[0], received[1], None, None), extra)
            elif not extra and (path := worker.take_active_path()) is not None:
                self.retire_worker(worker)
                yield path, Unchecked(LOST_FILE_REASON)
            yield from extra

    def _try_redispatch(self, worker: WorkerProcess, line: bytes, now: float) -> tuple[str | None, PathOutcome | None]:
        if not self.pending or not line.startswith(b"{"):
            return None, None
        next_path = self.pending.popleft()
        try:
            deadline = self._deadline_at(now)
            worker.assign(next_path, deadline)
            self.next_expiry = min(self.next_expiry, deadline)
            return next_path, None
        except WorkerSendError as error:
            self.retire_worker(worker)
            return None, (next_path, Unchecked(f"{LOST_FILE_REASON}: worker input failed: {error}"))

    def _read_ready_line(
        self, worker: WorkerProcess, deadline: float, extra: list[PathOutcome]
    ) -> tuple[str, bytes] | None:
        active_path = worker.active_path
        try:
            received = worker.read_line(deadline)
        except WorkerOutputError as error:
            self.retire_worker(worker)
            if active_path is not None:
                extra.append((active_path, Unchecked(str(error))))
            return None
        if received is None and worker.reached_eof:
            reason = worker.exit_failure_reason()
            self.retire_worker(worker)
            if active_path is not None:
                extra.append((active_path, Unchecked(reason)))
        return received

    def _decode_task(self, task: DecodedTask, extra: list[PathOutcome]) -> PathOutcome:
        worker, finished_path, raw_line, reassigned, send_error = task
        try:
            outcome = _decode(finished_path, raw_line)
        except WorkerOutputError as error:
            if (retry := reassigned or (send_error[0] if send_error is not None else None)) is not None:
                self.pending.appendleft(retry)
            if worker in self.workers:
                self.retire_worker(worker)
            return finished_path, Unchecked(str(error))
        if reassigned is None and worker in self.workers:
            self.idle_workers.append(worker)
        if send_error is not None:
            extra.append(send_error)
        return outcome

    def read_ready_workers(self) -> Iterator[tuple[str, Outcome]]:
        if not (ready := self.selector.select(timeout=1)):
            return
        now, to_decode, extra = monotonic(), list[DecodedTask](), list[tuple[str, Outcome]]()
        read_deadline = now + READ_DRAIN_SECONDS
        for key, _ in ready:
            if (received := self._read_ready_line(key.data, read_deadline, extra)) is not None:
                reassigned, send_error = self._try_redispatch(key.data, received[1], now)
                to_decode.append((key.data, received[0], received[1], reassigned, send_error))
        for task in to_decode:
            yield self._decode_task(task, extra)
        yield from extra

    def retire_idle_workers(self) -> None:
        while not self.pending and self.idle_workers:
            worker = self.idle_workers.popleft()
            self._unregister(worker)
            worker.close_input()
            self.closing.append(worker)

    def _unregister(self, worker: WorkerProcess) -> None:
        if worker.stdout_fd is not None:
            with suppress(KeyError, OSError, ValueError):
                self.selector.unregister(worker.stdout_fd)
        self.workers.discard(worker)

    def _deadline_at(self, now: float) -> float:
        rem = (len(self.pending) + self.worker_count - 1) // self.worker_count
        return now + WORKER_STARTUP_SECONDS + SECONDS_PER_FILE * rem

    def retire_worker(self, worker: WorkerProcess) -> None:
        self._unregister(worker)
        self.launch_error = None
        worker.close()

    def close(self) -> None:
        for worker in [w for w in (*self.workers, *self.closing) if w.begin_close()]:
            worker.finish_close()
        self.workers, self.idle_workers, self.closing = set[WorkerProcess](), deque[WorkerProcess](), []
        self.selector.close()
