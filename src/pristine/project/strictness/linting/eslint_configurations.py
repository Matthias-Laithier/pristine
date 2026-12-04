import json
from fnmatch import fnmatchcase

from pristine.project.repository.loading import Project
from pristine.project.repository.manifests import Manifest, table
from pristine.project.strictness.strictness import UnverifiedConfigError

SUPPORTED_CONFIG = ".eslintrc.json"
PACKAGE_CONFIG = "package.json"
PACKAGE_CONFIG_KEY = "eslintConfig"
FLAT_CONFIG_PATTERN = "eslint.config.*"
SUPPORTED_FLAT_CONFIGS = ("eslint.config.js", "eslint.config.mjs", "eslint.config.cjs", "eslint.config.ts")
UNSUPPORTED_CONFIG_MODE = "uses a configuration mode pristine does not statically support"
UNSUPPORTED_CONFIG_LOCATION = "uses a configuration location pristine does not statically support"
STRICT_PRESET = "@typescript-eslint/strict-type-checked"
REACT_HOOKS_PRESET = "plugin:react-hooks/recommended"
JSX_A11Y_PRESET = "plugin:jsx-a11y/recommended"
CONFIG_PAIR_LEN = 2
STRICT_TS_NAMES = frozenset(
    {
        "strictTypeChecked",
        "strictTypeCheckedOnly",
        "recommendedTypeChecked",
        "recommendedTypeCheckedOnly",
        "strict-type-checked",
        "recommended-type-checked",
    }
)
BENIGN_TS_NAMES = frozenset(
    {
        "recommended",
        "strict",
        "stylistic",
        "stylisticTypeChecked",
        "stylisticTypeCheckedOnly",
        "base",
        "eslintRecommended",
    }
)
REACT_HOOKS_PATHS = frozenset(
    {
        ("configs", "recommended"),
        ("configs", "recommended-latest"),
        ("configs", "flat", "recommended"),
        ("configs", "flat", "recommended-latest"),
        ("configs", "flat/recommended"),
        ("configs", "flat/recommended-latest"),
        ("flatConfigs", "recommended"),
        ("flatConfigs", "recommended-latest"),
    }
)
JSX_A11Y_PATHS = frozenset(
    {("flatConfigs", "recommended"), ("flatConfigs", "strict"), ("configs", "recommended"), ("configs", "strict")}
)
BENIGN_OTHER_PATHS = frozenset(
    {
        ("js", ("configs", "recommended")),
        ("js", ("configs", "all")),
        ("react-refresh", ("configs", "vite")),
        ("react-refresh", ("configs", "recommended")),
        ("react-refresh", ("configs", "flat", "vite")),
        ("react-refresh", ("configs", "flat", "recommended")),
        ("prettier", ()),
    }
)


def classify_flat_preset(role: str, tail: tuple[str, ...]) -> tuple[str | None, bool]:
    if role == "tseslint" and len(tail) == CONFIG_PAIR_LEN and tail[0] == "configs":
        return (STRICT_PRESET, True) if tail[1] in STRICT_TS_NAMES else (None, tail[1] in BENIGN_TS_NAMES)
    if role == "tseslint-configs" and len(tail) == 1:
        return (STRICT_PRESET, True) if tail[0] in STRICT_TS_NAMES else (None, tail[0] in BENIGN_TS_NAMES)
    if role == "react-hooks" and tail in REACT_HOOKS_PATHS:
        return REACT_HOOKS_PRESET, True
    if role == "jsx-a11y" and tail in JSX_A11Y_PATHS:
        return JSX_A11Y_PRESET, True
    return None, (role, tail) in BENIGN_OTHER_PATHS


def read_config(project: Project, path: str) -> dict[str, object]:
    text = project.reader.text(path)
    if text is None:
        raise UnverifiedConfigError(path, f"{path} is unreadable")
    try:
        document = json.loads(text)
    except json.JSONDecodeError as error:
        raise UnverifiedConfigError(path, f"{path} is not valid JSON ({error})") from error
    if not isinstance(document, dict):
        raise UnverifiedConfigError(path, f"the top level of {path} is not a JSON object")
    return dict[str, object](document)


def flat_config_path(project: Project) -> str | None:
    supported = next((name for name in SUPPORTED_FLAT_CONFIGS if name in project.entries), None)
    if supported is not None:
        return supported
    return next((entry for entry in sorted(project.entries) if fnmatchcase(entry, FLAT_CONFIG_PATTERN)), None)


def config_path(project: Project) -> str:
    flat_path = flat_config_path(project)
    if flat_path is not None:
        return flat_path
    return SUPPORTED_CONFIG if SUPPORTED_CONFIG in project.entries else PACKAGE_CONFIG


def package_config(manifest: Manifest | None) -> dict[str, object]:
    if manifest is None:
        raise UnverifiedConfigError(PACKAGE_CONFIG, f"{PACKAGE_CONFIG} is unreadable")
    return dict[str, object](table(manifest.settings, PACKAGE_CONFIG_KEY))


def unsupported_config(project: Project, manifests: list[Manifest]) -> tuple[str, str] | None:
    flat_path = flat_config_path(project)
    if flat_path is not None:
        return None if flat_path in SUPPORTED_FLAT_CONFIGS else (flat_path, UNSUPPORTED_CONFIG_MODE)
    if SUPPORTED_CONFIG in project.entries:
        return None
    root_config_path = next((entry for entry in sorted(project.entries) if fnmatchcase(entry, ".eslintrc*")), None)
    if root_config_path is not None:
        return root_config_path, UNSUPPORTED_CONFIG_MODE
    nested_manifest = next(
        (
            manifest
            for manifest in manifests
            if manifest.path != PACKAGE_CONFIG and PACKAGE_CONFIG_KEY in manifest.settings
        ),
        None,
    )
    if nested_manifest is not None:
        return nested_manifest.path, UNSUPPORTED_CONFIG_LOCATION
    return None
