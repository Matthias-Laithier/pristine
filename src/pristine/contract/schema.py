from dataclasses import dataclass

TOP_LEVEL_KEYS = frozenset(
    {
        "exclude",
        "service_dirs",
        "layers",
        "isolated",
        "boundaries",
        "forbidden_imports",
        "path_files",
        "entrypoints",
        "shared_dirs",
        "ownership",
        "empty_init_files",
    }
)
BOUNDARY_KEYS = frozenset({"from", "forbid", "reason"})
FORBIDDEN_IMPORT_KEYS = frozenset({"module", "reason", "allow_in"})
OWNERSHIP_KEYS = frozenset({"only_in", "calls", "imports", "reason"})


class ContractError(ValueError):
    def __init__(self, path: str, message: str) -> None:
        super().__init__(message)
        self.path = path
        self.message = message


@dataclass(frozen=True, slots=True)
class BoundaryRule:
    source: str
    forbid: tuple[str, ...]
    reason: str = ""


@dataclass(frozen=True, slots=True)
class ForbiddenImportRule:
    module: str
    reason: str = ""
    allow_in: tuple[str, ...] = ()


@dataclass(frozen=True, slots=True)
class OwnershipRule:
    only_in: tuple[str, ...]
    calls: tuple[str, ...] = ()
    imports: tuple[str, ...] = ()
    reason: str = ""


@dataclass(frozen=True, slots=True)
class RepoContract:
    source_path: str | None = None
    root_dir: str | None = None
    exclude: tuple[str, ...] = ()
    service_dirs: tuple[str, ...] = ()
    layers: tuple[str, ...] = ()
    isolated: tuple[str, ...] = ()
    boundaries: tuple[BoundaryRule, ...] = ()
    forbidden_imports: tuple[ForbiddenImportRule, ...] = ()
    path_files: tuple[str, ...] = ()
    entrypoints: tuple[str, ...] = ()
    shared_dirs: tuple[str, ...] = ()
    ownership: tuple[OwnershipRule, ...] = ()
    empty_init_files: bool = False

    @property
    def has_architecture_rules(self) -> bool:
        return bool(self.layers or self.isolated or self.boundaries or self.forbidden_imports or self.ownership)


def _check_keys(table: dict[str, object], allowed: frozenset[str], path: str, section: str) -> None:
    unknown = sorted(set(table) - allowed)
    if unknown:
        raise ContractError(path, f"unknown key in {section}: {', '.join(unknown)}")


def _string_list(table: dict[str, object], key: str, path: str, section: str) -> tuple[str, ...]:
    value = table.get(key)
    if value is None:
        return ()
    if not isinstance(value, list):
        raise ContractError(path, f"{section}.{key} must be a list of non-empty strings")
    items: list[str] = []
    for item in value:
        if not isinstance(item, str) or not item.strip():
            raise ContractError(path, f"{section}.{key} must be a list of non-empty strings")
        items.append(item.strip())
    return tuple(items)


def _required_string(table: dict[str, object], key: str, path: str, section: str) -> str:
    value = table.get(key)
    if not isinstance(value, str) or not value.strip():
        raise ContractError(path, f"{section}.{key} must be a non-empty string")
    return value.strip()


def _optional_string(table: dict[str, object], key: str, path: str, section: str) -> str:
    value = table.get(key)
    if value is None:
        return ""
    if not isinstance(value, str):
        raise ContractError(path, f"{section}.{key} must be a string")
    return value.strip()


def _optional_bool(table: dict[str, object], key: str, path: str, section: str) -> bool:
    value = table.get(key)
    if value is None:
        return False
    if not isinstance(value, bool):
        raise ContractError(path, f"{section}.{key} must be a boolean")
    return value


def _table_list(table: dict[str, object], key: str, path: str) -> list[dict[str, object]]:
    value = table.get(key)
    if value is None:
        return []
    if not isinstance(value, list) or not all(isinstance(item, dict) for item in value):
        raise ContractError(path, f"{key} must be a list of tables")
    return [dict[str, object](item) for item in value]


def _parse_boundary(entry: dict[str, object], path: str, index: int) -> BoundaryRule:
    section = f"boundaries[{index}]"
    _check_keys(entry, BOUNDARY_KEYS, path, section)
    source = _required_string(entry, "from", path, section)
    forbid = _string_list(entry, "forbid", path, section)
    if not forbid:
        raise ContractError(path, f"{section}.forbid must list at least one glob pattern")
    return BoundaryRule(source=source, forbid=forbid, reason=_optional_string(entry, "reason", path, section))


def _parse_forbidden_import(entry: dict[str, object], path: str, index: int) -> ForbiddenImportRule:
    section = f"forbidden_imports[{index}]"
    _check_keys(entry, FORBIDDEN_IMPORT_KEYS, path, section)
    module = _required_string(entry, "module", path, section)
    reason = _optional_string(entry, "reason", path, section)
    allow_in = _string_list(entry, "allow_in", path, section)
    return ForbiddenImportRule(module=module, reason=reason, allow_in=allow_in)


def _parse_ownership(entry: dict[str, object], path: str, index: int) -> OwnershipRule:
    section = f"ownership[{index}]"
    _check_keys(entry, OWNERSHIP_KEYS, path, section)
    only_in = _string_list(entry, "only_in", path, section)
    if not only_in:
        raise ContractError(path, f"{section}.only_in must list at least one glob pattern")
    calls = _string_list(entry, "calls", path, section)
    imports = _string_list(entry, "imports", path, section)
    if not calls and not imports:
        raise ContractError(path, f"{section} must list at least one of calls or imports")
    reason = _optional_string(entry, "reason", path, section)
    return OwnershipRule(only_in=only_in, calls=calls, imports=imports, reason=reason)


def parse_contract(raw: dict[str, object], path: str, root_dir: str | None = None) -> RepoContract:
    _check_keys(raw, TOP_LEVEL_KEYS, path, "pristine contract")
    boundaries = tuple(
        _parse_boundary(entry, path, index) for index, entry in enumerate(_table_list(raw, "boundaries", path))
    )
    forbidden = tuple(
        _parse_forbidden_import(entry, path, index)
        for index, entry in enumerate(_table_list(raw, "forbidden_imports", path))
    )
    ownership = tuple(
        _parse_ownership(entry, path, index) for index, entry in enumerate(_table_list(raw, "ownership", path))
    )
    return RepoContract(
        source_path=path,
        root_dir=root_dir,
        exclude=_string_list(raw, "exclude", path, "pristine contract"),
        service_dirs=_string_list(raw, "service_dirs", path, "pristine contract"),
        layers=_string_list(raw, "layers", path, "pristine contract"),
        isolated=_string_list(raw, "isolated", path, "pristine contract"),
        boundaries=boundaries,
        forbidden_imports=forbidden,
        path_files=_string_list(raw, "path_files", path, "pristine contract"),
        entrypoints=_string_list(raw, "entrypoints", path, "pristine contract"),
        shared_dirs=_string_list(raw, "shared_dirs", path, "pristine contract"),
        ownership=ownership,
        empty_init_files=_optional_bool(raw, "empty_init_files", path, "pristine contract"),
    )
