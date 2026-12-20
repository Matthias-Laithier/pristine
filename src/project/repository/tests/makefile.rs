use crate::project::repository::loading::SourceReader;
use crate::project::repository::makefile::{COMPLETE_GATE, FAST_GATE, load_makefile, reach};
use crate::project::repository::makefile_syntax::{is_plain_target, logical_lines, parse_makefile};
use crate::project::tests_support::TempProject;

#[test]
fn variables_expand_recursively() {
    let project = TempProject::with_makefile("RUN = uv run\nCMD = $(RUN) ruff\ncheck:\n\t$(CMD) check .\n");
    let reader = SourceReader::new(project.path());
    let makefile = load_makefile(&reader, "Makefile").expect("makefile");
    assert_eq!(makefile.expand("$(CMD) check ."), "uv run ruff check .");
    assert!(makefile.has_rule(FAST_GATE));
    assert_eq!(makefile.rule_names(), &[FAST_GATE.to_string()]);
    assert_eq!(makefile.named_rules().count(), 1);
}
#[test]
fn reach_follows_prerequisites_and_sub_makes() {
    let project = TempProject::with_makefile(
        "check: lint\n\tpristine check .\nlint:\n\truff check .\nci:\n\t$(MAKE) check\ncheck-all: ci\n",
    );
    let reader = SourceReader::new(project.path());
    let makefile = load_makefile(&reader, "Makefile").expect("makefile");
    let reached = reach(&makefile, COMPLETE_GATE);
    assert!(reached.targets.contains(FAST_GATE));
    assert!(reached.targets.contains("ci"));
    assert!(reached.commands.contains(&"ruff check .".to_string()));
}
#[test]
fn missing_makefiles_are_not_loaded() {
    let project = TempProject::new();
    let reader = SourceReader::new(project.path());
    assert!(load_makefile(&reader, "Makefile").is_none());
}
#[test]
fn rule_lines_are_parsed_not_recipes_or_assignments() {
    let text = "APP := app\n.PHONY: dev check\n dev check: install ## both\n\tcheck-all: not a rule\ncheck-all ?= assignment\ndefine SNIPPET\ncheck-all:\nendef\n";
    let syntax = parse_makefile(text, "Makefile");
    assert!(syntax.rules.contains_key("dev"));
    assert!(syntax.rules.contains_key("check"));
    assert!(!syntax.rules.contains_key("check-all"));
    assert!(syntax.special_targets.contains(&".PHONY".to_string()));
    assert_eq!(syntax.variables.get("APP").map(String::as_str), Some("app"));
}
#[test]
fn inline_recipe_and_error_prefixes_are_tracked() {
    let syntax = parse_makefile(
        "check: a | order\n\t-@ruff check . ; echo done\nall: check\n",
        "Makefile",
    );
    let check = syntax.rules.get("check").expect("check rule");
    assert_eq!(check.prerequisites, vec!["a".to_string()]);
    assert_eq!(check.recipe, vec!["ruff check . ; echo done".to_string()]);
    assert_eq!(
        check.ignored_error_commands,
        vec!["ruff check . ; echo done".to_string()]
    );
    assert_eq!(check.path, "Makefile");
    assert_eq!(check.line, 1);
}
#[test]
fn continuations_join_logical_lines() {
    let lines = logical_lines("check: a \\\n b\n\tcmd \\\n x\n");
    assert_eq!(lines[0], (1, "check: a   b".to_string()));
    assert_eq!(lines[1], (3, "\tcmd   x".to_string()));
}
#[test]
fn plain_targets_exclude_special_and_pattern_names() {
    assert!(is_plain_target("check"));
    assert!(!is_plain_target(".PHONY"));
    assert!(!is_plain_target("$(target)"));
    assert!(!is_plain_target("%.o"));
}
