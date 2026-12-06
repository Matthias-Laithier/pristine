import os
from collections.abc import Generator
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass
from pathlib import Path

from pristine.files.path_roles import RESULT_CACHE_DIRECTORY
from pristine.services.git import repository_root
from pristine.services.outcome_cache.files import STORE_PREFIX, prepared_store, user_secret
from pristine.services.outcome_cache.inputs import FileInputs, digest_of
from pristine.services.outcome_cache.store import OutcomeCache
from pristine.services.outcome_cache.toolchain import ToolchainUnavailable, cached_toolchain_info

USER_KEY_DIRECTORY = (".cache", "pristine")

type CacheLocations = tuple[Path, Path]


@dataclass(frozen=True)
class CacheSession:
    root: Path
    cwd: str
    secret: bytes
    fingerprint: str
    grammars: Path

    def store_location(self, command: tuple[str, ...]) -> Path | None:
        store = f"{STORE_PREFIX}{digest_of(self.fingerprint, self.cwd, *command).hex()}"
        try:
            return prepared_store(self.root, store)
        except OSError:
            return None

    def open_store(self, command: tuple[str, ...]) -> OutcomeCache | None:
        location = self.store_location(command)
        return None if location is None else OutcomeCache(location, FileInputs(self.cwd), self.secret)

    def open_data_store(self, name: str) -> tuple[Path, bytes] | None:
        digest = digest_of(self.fingerprint, self.cwd, name).hex()
        try:
            location = prepared_store(self.root, f"data-{digest}.json")
        except OSError:
            return None
        return location, self.secret


_ACTIVE_SESSION: ContextVar[CacheSession | None] = ContextVar("_ACTIVE_SESSION", default=None)


@contextmanager
def active_cache_session(session: CacheSession | None) -> Generator[None]:
    token = _ACTIVE_SESSION.set(session)
    try:
        yield
    finally:
        _ACTIVE_SESSION.reset(token)


def current_cache_session() -> CacheSession | None:
    return _ACTIVE_SESSION.get()


def open_active_cache(command: tuple[str, ...]) -> OutcomeCache | None:
    session = _ACTIVE_SESSION.get()
    return None if session is None else session.open_store(command)


def cache_locations(paths: list[Path], configured: str | None) -> CacheLocations | None:
    if configured is not None and configured != "":
        return Path(configured), Path(configured)
    try:
        key_directory = Path.home().joinpath(*USER_KEY_DIRECTORY)
        common = Path(os.path.commonpath([os.path.abspath(path) for path in paths]))
    except RuntimeError, ValueError:
        return None
    directory = common if common.is_dir() else common.parent
    return (repository_root(directory) or directory) / RESULT_CACHE_DIRECTORY, key_directory


def open_cache_session(locations: CacheLocations, grammar_cache_setting: str | None = None) -> CacheSession | None:
    root, key_directory = locations
    try:
        secret = user_secret(key_directory)
        fingerprint, grammars = cached_toolchain_info(key_directory, secret, grammar_cache_setting)
    except OSError, ToolchainUnavailable:
        return None
    return CacheSession(root, os.getcwd(), secret, fingerprint, grammars)


def open_outcome_cache(
    locations: CacheLocations, command: tuple[str, ...], grammar_cache_setting: str | None = None
) -> OutcomeCache | None:
    session = open_cache_session(locations, grammar_cache_setting)
    return None if session is None else session.open_store(command)
