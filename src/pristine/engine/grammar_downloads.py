import os
from pathlib import Path

from pristine.files.classification import BINARY_SNIFF_BYTES, is_generated, skip_reason
from pristine.services.grammars import LANGUAGE_BY_SUFFIX, cached_languages

DOWNLOAD_NOTICE = "pristine: downloading the {language} grammar (first use)"


def file_head(path: Path) -> bytes | None:
    try:
        with path.open("rb") as file:
            return file.read(BINARY_SNIFF_BYTES)
    except OSError:
        return None


def needs_grammar(path: Path) -> bool:
    head = file_head(path)
    return head is not None and skip_reason(path, head) is None and not is_generated(head.decode(errors="replace"))


def grammar_download_notices(paths: list[str]) -> list[str]:
    by_language: dict[str, list[str]] = {}
    for shown_path in paths:
        if (language := LANGUAGE_BY_SUFFIX.get(os.path.splitext(shown_path)[1].lower())) is not None:
            by_language.setdefault(language, []).append(shown_path)
    if not by_language:
        return []
    cached = cached_languages()
    return [
        DOWNLOAD_NOTICE.format(language=language)
        for language in sorted(by_language)
        if language not in cached and any(needs_grammar(Path(path)) for path in by_language[language])
    ]
