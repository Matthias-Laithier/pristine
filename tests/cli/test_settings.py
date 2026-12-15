from pathlib import Path

import pytest

from pristine.settings import Settings


def test_settings_from_env_reads_cache_and_primary_grammar_dir(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    cache_dir, primary, fallback = str(tmp_path / "cache"), str(tmp_path / "primary"), str(tmp_path / "fallback")
    monkeypatch.setenv("PRISTINE_CACHE_DIR", cache_dir)
    monkeypatch.setenv("TREE_SITTER_LANGUAGE_PACK_CACHE_DIR", primary)
    monkeypatch.setenv("TSLP_CACHE_DIR", fallback)
    assert Settings.from_env() == Settings(cache_dir=cache_dir, grammar_cache_dir=primary)


def test_settings_from_env_falls_back_to_tslp_cache_dir(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    fallback = str(tmp_path / "fallback")
    monkeypatch.delenv("PRISTINE_CACHE_DIR", raising=False)
    monkeypatch.delenv("TREE_SITTER_LANGUAGE_PACK_CACHE_DIR", raising=False)
    monkeypatch.setenv("TSLP_CACHE_DIR", fallback)
    assert Settings.from_env() == Settings(cache_dir=None, grammar_cache_dir=fallback)


def test_settings_from_env_defaults_to_none_when_unset(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("PRISTINE_CACHE_DIR", raising=False)
    monkeypatch.delenv("TREE_SITTER_LANGUAGE_PACK_CACHE_DIR", raising=False)
    monkeypatch.delenv("TSLP_CACHE_DIR", raising=False)
    assert Settings.from_env() == Settings(cache_dir=None, grammar_cache_dir=None)
