import os
import posixpath
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path

from pristine.files.discovery import relative_to
from pristine.project.strictness.jsonc import parse_jsonc

TSCONFIG_NAMES = ("tsconfig.json", "tsconfig.app.json", "jsconfig.json")
CONFIG_DIR_MARKER = "${configDir}"


@dataclass(frozen=True)
class TsPathRule:
    pattern: str
    base_dir: str
    targets: tuple[str, ...]


@dataclass(frozen=True)
class TsPathConfig:
    base_dirs: tuple[str, ...]
    rules: tuple[TsPathRule, ...]


def _read_json(path: Path) -> dict[str, object] | None:
    try:
        parsed = parse_jsonc(path.read_text(encoding="utf-8", errors="replace"))
    except OSError, ValueError:
        return None
    return dict[str, object](parsed) if isinstance(parsed, dict) else None


def _norm(base_dir: str, relative: str) -> str:
    return posixpath.normpath(posixpath.join(base_dir, relative))


def _expand(value: str, owner_dir: str) -> str:
    return value.replace(CONFIG_DIR_MARKER, owner_dir)


def _resolve_config_ref(base_dir: Path, raw_ref: str) -> Path | None:
    if not raw_ref.startswith("."):
        return None
    candidate = (base_dir / raw_ref).resolve()
    if candidate.is_file():
        return candidate
    if candidate.is_dir() and (candidate / "tsconfig.json").is_file():
        return (candidate / "tsconfig.json").resolve()
    if not raw_ref.endswith(".json"):
        with_ext = (base_dir / f"{raw_ref}.json").resolve()
        if with_ext.is_file():
            return with_ext
    return None


def _extends_paths(data: dict[str, object], base_dir: Path) -> list[Path]:
    raw = data.get("extends")
    items = [raw] if isinstance(raw, str) else ([i for i in raw if isinstance(i, str)] if isinstance(raw, list) else [])
    return [resolved for item in items if (resolved := _resolve_config_ref(base_dir, item)) is not None]


def _reference_paths(data: dict[str, object], base_dir: Path) -> list[Path]:
    raw = data.get("references")
    if not isinstance(raw, list):
        return []
    refs = (entry.get("path") for entry in raw if isinstance(entry, dict))
    return [resolved for ref in refs if isinstance(ref, str) and (resolved := _resolve_config_ref(base_dir, ref))]


def _extract_rules(raw_paths: object, base_dir: str, owner_dir: str) -> tuple[TsPathRule, ...]:
    if not isinstance(raw_paths, dict):
        return ()
    rules: list[TsPathRule] = []
    for pattern, targets in raw_paths.items():
        if not isinstance(pattern, str) or not isinstance(targets, list):
            continue
        clean = tuple(_expand(item, owner_dir) for item in targets if isinstance(item, str))
        if clean:
            rules.append(TsPathRule(pattern, base_dir, clean))
    return tuple(rules)


def _rule_priority(rule: TsPathRule) -> tuple[int, int]:
    if "*" not in rule.pattern:
        return (0, 0)
    prefix, _ = rule.pattern.split("*", 1)
    return (1, -len(prefix))


def _merge_configs(configs: list[TsPathConfig]) -> TsPathConfig | None:
    base_dirs = tuple(dict.fromkeys(base for cfg in configs for base in cfg.base_dirs))
    rules = tuple(sorted(dict.fromkeys(rule for cfg in configs for rule in cfg.rules), key=_rule_priority))
    return TsPathConfig(base_dirs, rules) if base_dirs or rules else None


def _load_inherited(
    data: dict[str, object], parent_dir: Path, owner_dir: str, seen: frozenset[Path]
) -> tuple[str | None, list[TsPathConfig]]:
    inherited_base: str | None = None
    inherited_configs: list[TsPathConfig] = []
    for parent in _extends_paths(data, parent_dir):
        parent_base, parent_cfg = _load_single(parent, owner_dir, seen)
        if parent_base is not None:
            inherited_base = parent_base
        if parent_cfg is not None:
            inherited_configs.append(parent_cfg)
    return inherited_base, inherited_configs


def _load_references(data: dict[str, object], parent_dir: Path, seen: frozenset[Path]) -> list[TsPathConfig]:
    loaded = (_load_single(ref, None, seen)[1] for ref in _reference_paths(data, parent_dir))
    return [cfg for cfg in loaded if cfg is not None]


def _load_single(
    config_path: Path, owner_dir: str | None = None, seen: frozenset[Path] = frozenset()
) -> tuple[str | None, TsPathConfig | None]:
    resolved = config_path.resolve()
    data = None if resolved in seen or not resolved.is_file() else _read_json(resolved)
    if data is None:
        return None, None
    next_seen = seen | {resolved}
    config_dir = resolved.parent.as_posix()
    active_owner = config_dir if owner_dir is None else owner_dir
    inherited_base, inherited_configs = _load_inherited(data, resolved.parent, active_owner, next_seen)
    raw_compiler = data.get("compilerOptions")
    compiler = dict[str, object](raw_compiler) if isinstance(raw_compiler, dict) else {}
    raw_base = compiler.get("baseUrl")
    own_base = (
        _norm(config_dir, _expand(raw_base, active_owner)) if isinstance(raw_base, str) and raw_base.strip() else None
    )
    effective_base = own_base or inherited_base
    has_own_paths = isinstance(compiler.get("paths"), dict)
    own_rules = _extract_rules(compiler.get("paths"), effective_base or config_dir, active_owner)
    own_bases = (effective_base,) if effective_base is not None else ()
    own_part = [TsPathConfig(own_bases, own_rules)] if own_rules or own_bases else []
    inherited_parts = (
        [TsPathConfig(cfg.base_dirs, ()) for cfg in reversed(inherited_configs)]
        if has_own_paths
        else list(reversed(inherited_configs))
    )
    parts = [*own_part, *inherited_parts, *_load_references(data, resolved.parent, next_seen)]
    return effective_base, _merge_configs(parts)


def _dir_ts_config(directory: Path) -> TsPathConfig | None:
    loaded = (_load_single(directory / name)[1] for name in TSCONFIG_NAMES)
    return _merge_configs([cfg for cfg in loaded if cfg is not None])


class TsConfigLookup:
    def __init__(self) -> None:
        self._cache: dict[Path, TsPathConfig | None] = {}

    def find(self, directory: str) -> TsPathConfig | None:
        start = Path(directory or ".").resolve()
        visited: list[Path] = []
        found: TsPathConfig | None = None
        for candidate in (start, *start.parents):
            if candidate in self._cache:
                found = self._cache[candidate]
                break
            visited.append(candidate)
            found = _dir_ts_config(candidate)
            if found is not None or (candidate / ".git").exists():
                break
        for directory_path in visited:
            self._cache[directory_path] = found
        return found


def find_ts_config(directory: str) -> TsPathConfig | None:
    return TsConfigLookup().find(directory)


def _match_rule(specifier: str, rule: TsPathRule) -> Iterator[str]:
    if "*" not in rule.pattern:
        return iter(_norm(rule.base_dir, target) for target in rule.targets) if specifier == rule.pattern else iter(())
    prefix, suffix = rule.pattern.split("*", 1)
    if not (
        specifier.startswith(prefix) and specifier.endswith(suffix) and len(specifier) >= len(prefix) + len(suffix)
    ):
        return iter(())
    matched = specifier[len(prefix) : len(specifier) - len(suffix) if suffix else None]
    return iter(_norm(rule.base_dir, target.replace("*", matched, 1)) for target in rule.targets)


def alias_targets(specifier: str, config: TsPathConfig, current: str | None = None) -> Iterator[str]:
    cwd = os.path.realpath(os.getcwd()) if current is None else current
    for rule in sorted(config.rules, key=_rule_priority):
        for resolved in _match_rule(specifier, rule):
            yield relative_to(resolved, cwd)
    for base_dir in config.base_dirs:
        yield relative_to(_norm(base_dir, specifier), cwd)
