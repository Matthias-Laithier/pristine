import re

from pristine.checks.core.placement.clusters.cluster_graph import compact_clusters, link_all
from pristine.syntax.match_groups import group_text

SCRIPT_NOISE = re.compile(r"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|\"(?:\\.|[^\"\\\n])*\"|`(?:\\.|[^`\\])*`", re.DOTALL)
SCRIPT_DECL = re.compile(
    r"^(?P<export>export\s+(?:default\s+)?)?(?:declare\s+)?(?:async\s+)?"
    r"(?:function\*?|const|let|var|class|interface|type|enum)\s+(?P<name>[A-Za-z_$][\w$]*)",
    re.MULTILINE,
)
IDENTIFIERS = re.compile(r"\b[A-Za-z_$][\w$]*\b")


def _strip_noise(match: re.Match[str]) -> str:
    raw = match.group()
    if not raw.startswith("`"):
        return "\n" * raw.count("\n")
    out, i, depth = list[str](), 1, 0
    while i < len(raw) - 1:
        ch = raw[i]
        if depth == 0 and raw[i : i + 2] == "${":
            depth, i = 1, i + 2
            out.append(" ")
        elif depth == 0 and ch == "\\":
            i += 2
        else:
            depth += ((ch == "{") - (ch == "}")) if depth else 0
            out.append(ch if depth or ch == "\n" else " ")
            i += 1
    return "".join(out)


def script_clusters(text: str, min_public: int) -> str:
    if text.count("export") < min_public:
        return ""
    cleaned = SCRIPT_NOISE.sub(_strip_noise, text)
    names = [(m, name) for m in SCRIPT_DECL.finditer(cleaned) if (name := group_text(m, "name")) is not None]
    public = {name for m, name in names if m["export"] is not None}
    if len(public) < min_public:
        return ""
    declared, neighbors = {name for _, name in names}, dict[str, set[str]]()
    for (match, name), end in zip(names, [*(m.start() for m, _ in names[1:]), len(cleaned)], strict=True):
        link_all(neighbors, name, set(IDENTIFIERS.findall(cleaned, match.start(), end)) & declared - {name})
    return compact_clusters(public, neighbors)


__all__ = ["script_clusters"]
