from __future__ import annotations

from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[1]
RULES_DIR = REPO_ROOT / "pkg" / "checks" / "src" / "rules"
REGISTRY_GENERATED_FILE = REPO_ROOT / "pkg" / "checks" / "src" / "registry_generated.blood"
TS_VENDOR_ROOT = REPO_ROOT / "pkg" / "ts_ffi" / "vendor" / "tree-sitter"
