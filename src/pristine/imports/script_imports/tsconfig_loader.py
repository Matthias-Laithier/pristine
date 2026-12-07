import json
import os
import posixpath
from dataclasses import dataclass, field
from pathlib import Path

from pristine.project.strictness.jsonc import parse_jsonc

TSCONFIG_NAMES = ("tsconfig.json", "tsconfig.app.json", "jsconfig.json")
CONFIG_DIR_MARKER = "${configDir}"


@dataclass(frozen=True, slots=True)
class TsPathRule:
    pattern: str
    base_dir: str
    targets: tuple[str, ...]
    has_wildcard: bool = field(init=False, compare=False, repr=False)
    prefix: str = field(init=False, compare=False, repr=False)
    suffix: str = field(init=False, compare=False, repr=False)

    def __post_init__(self) -> None:
        if "*" in self.pattern:
            prefix, suffix = self.pattern.split("*", 1)
            object.__setattr__(self, "has_wildcard", True)
            object.__setattr__(self, "prefix", prefix)
            object.__setattr__(self, "suffix", suffix)
        else:
            object.__setattr__(self, "has_wildcard", False)
            object.__setattr__(self, "prefix", self.pattern)
            object.__setattr__(self, "suffix", "")


@dataclass(frozen=True, slots=True)
class TsPathConfig:
    base_dirs: tuple[str, ...]
    rules: tuple[TsPathRule, ...]


def norm_path(base_dir: str, relative: str) -> str:
    return posixpath.normpath(posixpath.join(base_dir, relative))


def _read_json(path: Path) -> dict[str, object] | None:
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            text = handle.read()
    except OSError:
        return None
    try:
        parsed: object = json.loads(text)
    except ValueError:
        try:
            parsed = parse_jsonc(text)
        except ValueError:
            return None
    return dict[str, object](parsed) if isinstance(parsed, dict) else None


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


def _compiler_options(data: dict[str, object]) -> dict[str, object]:
    raw = data.get("compilerOptions")
    return dict[str, object](raw) if isinstance(raw, dict) else {}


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
    compiler = _compiler_options(data)
    raw_base = compiler.get("baseUrl")
    own_base = (
        norm_path(config_dir, _expand(raw_base, active_owner))
        if isinstance(raw_base, str) and raw_base.strip()
        else None
    )
    effective_base = own_base or inherited_base
    own_rules = _extract_rules(compiler.get("paths"), effective_base or config_dir, active_owner)
    own_bases = (effective_base,) if effective_base is not None else ()
    own_part = [TsPathConfig(own_bases, own_rules)] if own_rules or own_bases else []
    inherited_parts = (
        [TsPathConfig(cfg.base_dirs, ()) for cfg in reversed(inherited_configs)]
        if isinstance(compiler.get("paths"), dict)
        else list(reversed(inherited_configs))
    )
    parts = [*own_part, *inherited_parts, *_load_references(data, resolved.parent, next_seen)]
    return effective_base, _merge_configs(parts)


def dir_ts_config(directory: Path | str) -> TsPathConfig | None:
    base = directory if isinstance(directory, str) else os.fspath(directory)
    found: list[TsPathConfig] = []
    for name in TSCONFIG_NAMES:
        candidate = f"{base}/{name}"
        if os.path.isfile(candidate) and (cfg := _load_single(Path(candidate))[1]) is not None:
            found.append(cfg)
    return _merge_configs(found) if found else None
