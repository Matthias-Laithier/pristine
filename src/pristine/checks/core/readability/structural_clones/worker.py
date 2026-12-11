from pristine.checks.core.readability.function_clones.worker import parse_script_functions, run_worker_loop
from pristine.checks.core.readability.structural_clones.script_shapes import script_structural_from_functions
from pristine.reports.outcomes import Checked, Outcome


def inspect(path: str) -> Outcome:
    parsed = parse_script_functions(path, "STR-22")
    if not isinstance(parsed, tuple):
        return parsed
    language, content, functions, reads = parsed
    records = script_structural_from_functions(functions, language, content, full_count=False)
    return Checked([], reads, structural_blocks=records)


def main() -> None:
    run_worker_loop(inspect)


if __name__ == "__main__":
    main()
