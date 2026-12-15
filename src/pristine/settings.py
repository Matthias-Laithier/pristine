import os
from dataclasses import dataclass
from typing import Self


@dataclass(frozen=True)
class Settings:
    cache_dir: str | None = None
    grammar_cache_dir: str | None = None

    @classmethod
    def from_env(cls) -> Self:
        return cls(
            cache_dir=os.environ.get("PRISTINE_CACHE_DIR"),
            grammar_cache_dir=os.environ.get("TREE_SITTER_LANGUAGE_PACK_CACHE_DIR") or os.environ.get("TSLP_CACHE_DIR"),
        )
