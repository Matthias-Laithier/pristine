import os


def _resolve_child(directory: str, name: str) -> str:
    if name == "..":
        return os.path.dirname(directory)
    if not name or name == ".":
        return directory
    candidate = os.path.join(directory, name)
    return os.path.realpath(candidate) if os.path.islink(candidate) else candidate


class PathResolver:
    def __init__(self, *, cache_ancestors: bool = False) -> None:
        self.directories: dict[str, str] = {}
        self.cache_ancestors = cache_ancestors

    def resolve_dir(self, directory: str) -> str:
        real = self.directories.get(directory)
        if real is not None:
            return real
        if not self.cache_ancestors:
            real = self.directories[directory] = os.path.realpath(directory)
            return real
        pending: list[tuple[str, str]] = []
        while real is None:
            parent, name = os.path.split(directory)
            if parent == directory:
                real = self.directories[directory] = os.path.realpath(directory)
                break
            pending.append((directory, name))
            directory = parent
            real = self.directories.get(directory)
        for path, name in reversed(pending):
            real = self.directories[path] = _resolve_child(real, name)
        return real

    def resolve(self, location: str, *, symlink: bool | None = None) -> str:
        directory, separator, name = location.rpartition("/")
        base = self.resolve_dir(directory or separator)
        candidate = location if base == directory and directory != separator else os.path.join(base, name)
        if symlink is None:
            symlink = os.path.islink(candidate)
        return os.path.realpath(candidate) if symlink else candidate
