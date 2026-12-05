import json
import os
import subprocess
from collections.abc import Callable
from contextlib import suppress
from time import monotonic

from pristine.reports.outcome_lines import decoded_outcome
from pristine.reports.outcomes import Checked, Outcome

PROCESS_STOP_SECONDS = 5
EXIT_STATUS_WAIT_SECONDS = 1
READ_CHUNK_BYTES = 65536
LOST_FILE_REASON = "the parser crashed or timed out on this file"
UNREPORTED_FILE_REASON = "the worker finished without reporting this file"


class WorkerSendError(Exception):
    pass


class WorkerOutputError(Exception):
    pass


class WorkerProcess:
    def __init__(self, process: subprocess.Popen[bytes], clock: Callable[[], float] = monotonic) -> None:
        self.process = process
        self.active_path: str | None = None
        self.buffer = bytearray()
        self.reached_eof = False
        self.deadline = 0.0
        self.clock = clock
        self.stdout_fd = process.stdout.fileno() if process.stdout is not None else None
        self.write_stdin = process.stdin.write if process.stdin is not None else None
        self.flush_stdin = process.stdin.flush if process.stdin is not None else None
        if self.stdout_fd is not None:
            os.set_blocking(self.stdout_fd, False)

    def assign(self, path: str, deadline: float) -> None:
        write, flush = self.write_stdin, self.flush_stdin
        if write is None or flush is None:
            raise WorkerSendError("the worker stdin pipe was not opened")
        request = (json.dumps(path) + "\n").encode()
        try:
            write(request)
            flush()
        except OSError as error:
            raise WorkerSendError(str(error)) from error
        self.active_path = path
        self.deadline = deadline

    def read_outcome(self, read_deadline: float) -> tuple[str, Outcome] | None:
        fd = self.stdout_fd
        if fd is None:
            raise WorkerOutputError(f"{LOST_FILE_REASON}: the worker stdout pipe was not opened")
        while not self.reached_eof:
            try:
                chunk = os.read(fd, READ_CHUNK_BYTES)
            except BlockingIOError:
                return None
            except OSError as error:
                raise WorkerOutputError(f"{LOST_FILE_REASON}: worker output failed: {error}") from error
            if not chunk:
                self.reached_eof = True
                return None
            offset = len(self.buffer)
            self.buffer.extend(chunk)
            if (newline := chunk.find(b"\n")) >= 0:
                return self.outcome_at(offset + newline)
            if self.clock() >= read_deadline:
                return None
        return None

    def take_active_path(self) -> str | None:
        path = self.active_path
        self.active_path = None
        return path

    def outcome_at(self, newline: int) -> tuple[str, Outcome]:
        line = bytes(self.buffer[:newline])
        del self.buffer[: newline + 1]
        if self.active_path is None:
            raise WorkerOutputError(f"{LOST_FILE_REASON}: the worker sent an unassigned outcome")
        try:
            path, outcome = decoded_outcome(line.decode(errors="replace"))
        except ValueError as error:
            raise WorkerOutputError(f"{UNREPORTED_FILE_REASON}: malformed worker output: {error}") from error
        if path != self.active_path:
            raise WorkerOutputError(f"{LOST_FILE_REASON}: the worker reported another path")
        if isinstance(outcome, Checked) and any(finding.path != self.active_path for finding in outcome.findings):
            raise WorkerOutputError(f"{LOST_FILE_REASON}: a finding reported another path")
        active_path = self.active_path
        self.active_path = None
        self.buffer.clear()
        return active_path, outcome

    def exit_failure_reason(self) -> str:
        try:
            return_code = self.process.wait(timeout=EXIT_STATUS_WAIT_SECONDS)
        except subprocess.TimeoutExpired:
            return_code = None
        if return_code == 0:
            return f"{UNREPORTED_FILE_REASON}: worker exit status 0"
        if return_code is None:
            return f"{LOST_FILE_REASON}: the worker closed stdout without exiting"
        return f"{LOST_FILE_REASON}: worker exit status {return_code}"

    def close_input(self) -> None:
        if self.process.stdin is not None:
            with suppress(OSError):
                self.process.stdin.close()

    def close(self) -> None:
        for stream in (self.process.stdin, self.process.stdout):
            if stream is None:
                continue
            with suppress(OSError):
                stream.close()
        if self.process.poll() is None:
            self.stop()

    def stop(self) -> None:
        self.process.terminate()
        try:
            self.process.wait(timeout=PROCESS_STOP_SECONDS)
        except subprocess.TimeoutExpired:
            self.process.kill()
            with suppress(subprocess.TimeoutExpired):
                self.process.wait(timeout=PROCESS_STOP_SECONDS)
