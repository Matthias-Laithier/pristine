from pristine.checks.composition.parameter_mutation import python, scripts
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding
from pristine.syntax.parsing import ParsedFile

SCRIPT_LANGUAGES = frozenset({"typescript", "tsx"})
PYTHON_TOKENS = ("[", *python.IN_PLACE_METHODS)
SCRIPT_TOKENS = ("=", "++", "--", "delete", *scripts.ARRAY_MUTATORS, *scripts.MAP_MUTATORS)


def check_parameter_mutation(parsed: ParsedFile) -> list[Finding]:
    if parsed.is_test:
        return []
    if parsed.language == "python":
        has_candidate = "def " in parsed.text and any(token in parsed.text for token in PYTHON_TOKENS)
        return python.check_parameter_mutation(parsed) if has_candidate else []
    if parsed.language in SCRIPT_LANGUAGES and any(token in parsed.text for token in SCRIPT_TOKENS):
        return scripts.check_parameter_mutation(parsed)
    return []


CHECK = FileCheck(
    check_id=python.CHECK_ID,
    title="Parameter Mutation",
    summary=(
        "Public, undecorated Python module-level functions outside tests, never passed as a callback in their module, "
        "that write or delete an item of one of their "
        "parameters, or call an in-place method on a parameter annotated as a builtin mutable collection, "
        "without rebinding it first. TS: public module-level functions and assigned arrows writing typed array, Map, "
        "Record, or inline object parameters, or calling known array/Map mutators, with no rebinding or callback use."
    ),
    run=check_parameter_mutation,
)
