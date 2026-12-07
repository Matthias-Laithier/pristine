import json
import re

from pristine.syntax.match_groups import group_text

JSON_STRING = r'("(?:[^"\\\n]|\\.)*")'
STRING_OR_COMMENT = re.compile(JSON_STRING + r"|//[^\n]*|/\*.*?\*/", re.DOTALL)
STRING_OR_TRAILING_COMMA = re.compile(JSON_STRING + r"|,(?=\s*[}\]])")


def parse_jsonc(text: str) -> object:
    stripped = text.removeprefix("\ufeff")
    try:
        return json.loads(stripped)
    except json.JSONDecodeError:
        without_comments = STRING_OR_COMMENT.sub(lambda match: group_text(match, 1) or " ", stripped)
        return json.loads(STRING_OR_TRAILING_COMMA.sub(lambda match: group_text(match, 1) or "", without_comments))
