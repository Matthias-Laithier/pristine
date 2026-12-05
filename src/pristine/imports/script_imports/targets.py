import posixpath
from collections.abc import Iterator

SCRIPT_SUFFIXES = (".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts")
_SCRIPT_SUFFIX_SET = frozenset(SCRIPT_SUFFIXES)
INDEX_MODULE = "index"
COMPILED_TO_SOURCE_SUFFIXES = {".js": (".ts", ".tsx"), ".jsx": (".tsx",), ".mjs": (".mts",), ".cjs": (".cts",)}
_COMPILED_SOURCE_PAIRS = tuple(
    (compiled, src_ext, len(src_ext))
    for compiled, sources in COMPILED_TO_SOURCE_SUFFIXES.items()
    for src_ext in sources
)


def _norm(base_dir: str, relative: str) -> str:
    return posixpath.normpath(posixpath.join(base_dir, relative))


def _fast_dot_norm(directory: str, specifier: str) -> str | None:
    if ".." in specifier:
        return None
    tail = specifier[2:]
    if not tail or "/./" in tail:
        return None
    if not directory or directory == ".":
        return tail
    return None if directory.endswith("/") else f"{directory}/{tail}"


def _fast_parent_norm(directory: str, specifier: str) -> str | None:
    if not directory or directory[0] in ("/", ".") or "/./" in specifier:
        return None
    cur_dir, cur_spec = directory, specifier
    while cur_spec.startswith("../") and cur_dir:
        slash = cur_dir.rfind("/")
        cur_dir = cur_dir[:slash] if slash >= 0 else ""
        cur_spec = cur_spec[3:]
    if not cur_spec or ".." in cur_spec or cur_spec.startswith("./"):
        return None
    return f"{cur_dir}/{cur_spec}" if cur_dir else cur_spec


def fast_norm(directory: str, specifier: str) -> str:
    if "//" in specifier or specifier.endswith(("/", "/.")):
        return _norm(directory, specifier)
    if specifier.startswith("./") and (resolved := _fast_dot_norm(directory, specifier)) is not None:
        return resolved
    if specifier.startswith("../") and (resolved := _fast_parent_norm(directory, specifier)) is not None:
        return resolved
    return _norm(directory, specifier)


def candidate_paths(target: str) -> Iterator[str]:
    stem, suffix = posixpath.splitext(target)
    if suffix in _SCRIPT_SUFFIX_SET:
        yield target
    yield from (f"{target}{ext}" for ext in SCRIPT_SUFFIXES)
    yield from (posixpath.join(target, f"{INDEX_MODULE}{ext}") for ext in SCRIPT_SUFFIXES)
    yield from (f"{stem}{source_suffix}" for source_suffix in COMPILED_TO_SOURCE_SUFFIXES.get(suffix, ()))


def _script_suffix(path: str) -> str:
    dot = path.rfind(".")
    slash = path.rfind("/")
    if dot <= slash + 1:
        return ""
    return posixpath.splitext(path)[1] if path[slash + 1] == "." else path[dot:]


def _index_ext_barrels(index: dict[str, str], ext: str, paths: list[str]) -> None:
    index_name = f"{INDEX_MODULE}{ext}"
    with_slash = f"/{index_name}"
    trim = len(with_slash)
    for path in paths:
        if path.endswith(with_slash):
            index.setdefault(path[:-trim] or "/", path)
        elif path == index_name:
            index.setdefault("", path)


def _index_compiled_sources(index: dict[str, str], by_ext: dict[str, list[str]]) -> None:
    for compiled, src_ext, src_len in _COMPILED_SOURCE_PAIRS:
        for path in by_ext[src_ext]:
            index.setdefault(f"{path[:-src_len]}{compiled}", path)


def build_target_index(known_paths: set[str]) -> dict[str, str]:
    index: dict[str, str] = {}
    by_ext: dict[str, list[str]] = {ext: [] for ext in SCRIPT_SUFFIXES}
    for path in known_paths:
        if (ext := _script_suffix(path)) in by_ext:
            index[path] = path
            by_ext[ext].append(path)
    for ext in SCRIPT_SUFFIXES:
        ext_len = len(ext)
        for path in by_ext[ext]:
            index.setdefault(path[:-ext_len], path)
    for ext in SCRIPT_SUFFIXES:
        _index_ext_barrels(index, ext, by_ext[ext])
    _index_compiled_sources(index, by_ext)
    return index
