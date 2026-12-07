import os
import subprocess
from collections.abc import Callable
from contextlib import suppress
from json.encoder import encode_basestring_ascii
from time import monotonic

from pristine.reports.outcome_lines import decoded_outcome
from pristine.reports.outcomes import Checked, Outcome

PROCESS_STOP_SECONDS = 5
EXIT_STATUS_WAIT_SECONDS = 1
READ_CHUNK_BYTES = 262144
LOST_FILE_REASON = "the parser crashed or timed out on this file"
UNREPORTED_FILE_REASON = "the worker finished without reporting this file"


class WorkerSendError(Exception):
    pass


class WorkerOutputError(Exception):
    pass


def _write_remaining(fd: int, data: bytes, written: int) -> None:
    view = memoryview(data)
    while written < len(view):
        if written <= 0:
            raise OSError("short write to worker stdin")
        view = view[written:]
        written = os.write(fd, view)


def _check_finding_paths(outcome: Outcome, expected_path: str) -> None:
    if not isinstance(outcome, Checked) or not outcome.findings:
        return
    for finding in outcome.findings:
        if finding[0] != expected_path:
            raise WorkerOutputError(f"{LOST_FILE_REASON}: a finding reported another path")


def decode_outcome_line(expected_path: str, raw_line: bytes) -> tuple[str, Outcome]:
    try:
        path, outcome = decoded_outcome(raw_line.decode(errors="replace"))
    except ValueError as error:
        raise WorkerOutputError(f"{UNREPORTED_FILE_REASON}: malformed worker output: {error}") from error
    if path != expected_path:
        raise WorkerOutputError(f"{LOST_FILE_REASON}: the worker reported another path")
    _check_finding_paths(outcome, expected_path)
    return expected_path, outcome


class WorkerProcess:
    def __init__(self, process: subprocess.Popen[bytes], clock: Callable[[], float] = monotonic) -> None:
        self.process = process
        self.active_path: str | None = None
        self.buffer = bytearray()
        self.reached_eof = False
        self.deadline = 0.0
        self.clock = clock
        self.stdout_fd = process.stdout.fileno() if process.stdout is not None else None
        self.stdin_fd = process.stdin.fileno() if process.stdin is not None else None
        if self.stdout_fd is not None:
            os.set_blocking(self.stdout_fd, False)

    def assign(self, path: str, deadline: float) -> None:
        fd = self.stdin_fd
        if fd is None:
            raise WorkerSendError("the worker stdin pipe was not opened")
        request = f"{encode_basestring_ascii(path)}\n".encode()
        try:
            written = os.write(fd, request)
            if written < len(request):
                _write_remaining(fd, request, written)
        except OSError as error:
            raise WorkerSendError(str(error)) from error
        self.active_path = path
        self.deadline = deadline

    def _complete_line(self, chunk: bytes, newline: int) -> tuple[str, bytes]:
        active_path = self.active_path
        if active_path is None:
            raise WorkerOutputError(f"{LOST_FILE_REASON}: the worker sent an unassigned outcome")
        self.active_path = None
        if not self.buffer:
            return active_path, chunk if newline == len(chunk) - 1 else chunk[:newline]
        offset = len(self.buffer)
        self.buffer.extend(chunk)
        line = bytes(self.buffer[: offset + newline])
        self.buffer.clear()
        return active_path, line

    def read_line(self, read_deadline: float) -> tuple[str, bytes] | None:
        fd = self.stdout_fd
        if fd is None:
            raise WorkerOutputError(f"{LOST_FILE_REASON}: the worker stdout pipe was not opened")
        buf = self.buffer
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
            newline = chunk.find(b"\n")
            if newline >= 0:
                return self._complete_line(chunk, newline)
            buf.extend(chunk)
            if self.clock() >= read_deadline:
                return None
        return None

    def read_outcome(self, read_deadline: float) -> tuple[str, Outcome] | None:
        received = self.read_line(read_deadline)
        if received is None:
            return None
        return decode_outcome_line(received[0], received[1])

    def take_active_path(self) -> str | None:
        path = self.active_path
        self.active_path = None
        return path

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

    def begin_close(self) -> bool:
        for stream in (self.process.stdin, self.process.stdout):
            if stream is None:
                continue
            with suppress(OSError):
                stream.close()
        if self.process.poll() is not None:
            return False
        with suppress(OSError):
            self.process.terminate()
        return True

    def finish_close(self) -> None:
        try:
            self.process.wait(timeout=PROCESS_STOP_SECONDS)
        except subprocess.TimeoutExpired:
            with suppress(OSError):
                self.process.kill()
            with suppress(subprocess.TimeoutExpired):
                self.process.wait(timeout=PROCESS_STOP_SECONDS)

    def close(self) -> None:
        if self.begin_close():
            self.finish_close()
