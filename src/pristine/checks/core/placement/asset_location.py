import os
import re
from pathlib import PurePosixPath

from pristine.checks.definitions import PathCheck
from pristine.files.path_roles import VENDORED_DIRECTORIES, holds_test_material
from pristine.reports.findings import Finding, Severity

CHECK_ID = "STR-7"
ASSET_SUFFIXES = frozenset(
    {".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".ico"}
    | {".woff", ".woff2", ".ttf", ".otf", ".eot", ".mp3", ".wav", ".mp4", ".webm"}
)
ASSET_FOLDER_NAMES = frozenset({"assets", "_assets"})
FRAMEWORK_FOLDER_SUFFIXES = (".xcassets", ".lproj", ".bundle")
DOCUMENTATION_SUFFIXES = frozenset({".md", ".mdx", ".rst", ".adoc"})
GOLDEN_FOLDER_PATTERN = re.compile(r".*(snapshots|goldens)")
NEXT_APP_FILE_STEMS = re.compile(r"(favicon|icon|apple-icon|opengraph-image|twitter-image)\d*")
EXEMPT_FOLDER_NAMES = (
    frozenset({"public", "static", "_static", "res", "resources", "wwwroot", "fastlane", "src-tauri"})
    | {"docs", "doc", "documentation", "screenshots", "dist", "build"}
    | VENDORED_DIRECTORIES
)
MOVE_HINT = "move it into the component's assets/ folder, under a type or feature subfolder"


def is_exempt_folder(name: str) -> bool:
    return (
        name in EXEMPT_FOLDER_NAMES
        or name.startswith(".")
        or name.endswith(FRAMEWORK_FOLDER_SUFFIXES)
        or holds_test_material(name)
        or GOLDEN_FOLDER_PATTERN.fullmatch(name) is not None
    )


def asset_finding(path: str, documented_folders: set[str]) -> Finding | None:
    asset_path = PurePosixPath(path)
    if str(asset_path.parent) in documented_folders:
        return None
    folders = [name.lower() for name in asset_path.parts[:-1]]
    if any(is_exempt_folder(name) for name in folders) or (
        "app" in folders and NEXT_APP_FILE_STEMS.fullmatch(asset_path.stem) is not None
    ):
        return None
    if not any(name in ASSET_FOLDER_NAMES or name.endswith(".assets") for name in folders):
        return Finding(
            path,
            1,
            CHECK_ID,
            Severity.ERROR,
            f"static asset sits outside an assets/ folder; {MOVE_HINT}, or out of the repository if it is generated",
        )
    if folders[-1] in ASSET_FOLDER_NAMES:
        return Finding(path, 1, CHECK_ID, Severity.WARNING, f"loose file at the root of assets/; {MOVE_HINT}")
    return None


def check_asset_location(paths: list[str]) -> list[Finding]:
    assets: list[str] = []
    documented: set[str] = set()
    for raw in paths:
        suffix = os.path.splitext(raw)[1].lower()
        if suffix in ASSET_SUFFIXES:
            assets.append(raw)
        elif suffix in DOCUMENTATION_SUFFIXES:
            documented.add(os.path.dirname(raw) or ".")
    if not assets:
        return []
    return [finding for path in assets if (finding := asset_finding(path, documented)) is not None]


CHECK = PathCheck(
    check_id=CHECK_ID,
    title="Asset Placement",
    summary=(
        "Images, icons, fonts, audio, and video outside an assets/ folder, or loose at the root of assets/. "
        "Framework locations (public/, static/, Android res/, *.xcassets, Next.js app icons), documentation, "
        "test fixtures, and dot folders such as .github/ are exempt."
    ),
    run=check_asset_location,
)
