use crate::checks::composition::architecture_a::test_support::{
    TempRepo, check_repo_paths, write_and_check, write_tree,
};
use crate::checks::rules::dep_9_coupling_budgets::CHECK;
use crate::reports::findings::{Finding, Severity};
fn check(label: &str, files: Vec<(String, String)>) -> Vec<Finding> {
    let repo = TempRepo::new(label);
    write_and_check(&repo, &files, CHECK.run)
}
fn modules(count: usize, prefix: &str, value: &str) -> Vec<(String, String)> {
    (0..count)
        .map(|index| {
            (
                format!("src/{prefix}{index}.ts"),
                format!("export const {value}{index} = {index};\n"),
            )
        })
        .collect()
}
fn imports(count: usize, prefix: &str, value: &str) -> String {
    (0..count)
        .map(|index| format!("import {{ {value}{index} }} from './{prefix}{index}';"))
        .collect::<Vec<_>>()
        .join("\n")
}
fn values(count: usize, value: &str) -> String {
    (0..count)
        .map(|index| format!("{value}{index}"))
        .collect::<Vec<_>>()
        .join(" + ")
}
fn fan_out_tree(count: usize, filename: &str) -> Vec<(String, String)> {
    let mut files = modules(count, "m", "v");
    let imports = imports(count, "m", "v");
    let total = values(count, "v");
    files.push((
        filename.to_string(),
        format!("{imports}\nexport const total = {total};\n"),
    ));
    files
}
fn hub_tree(deps: usize, importers: usize, hub: &str) -> Vec<(String, String)> {
    let mut tree = modules(deps, "d", "d");
    let imports = imports(deps, "d", "d");
    let total = values(deps, "d");
    tree.push((
        format!("src/{hub}.ts"),
        format!("{imports}\nexport const {hub} = {total};\n"),
    ));
    for index in 0..importers {
        let source = format!("import {{ {hub} }} from './{hub}';\nexport const c{index} = {hub};\n");
        tree.push((format!("src/c{index}.ts"), source));
    }
    tree
}
#[test]
fn fan_out_thresholds_flag_over_target_and_hard_limit_errors() {
    assert!(check("dep9-ok", fan_out_tree(12, "src/orchestrator.ts")).is_empty());
    let findings = check("dep9-over-target", fan_out_tree(13, "src/orchestrator.ts"));
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, Severity::Error);
    assert_eq!(findings[0].path, "src/orchestrator.ts");
    assert_eq!(findings[0].line, 1);
    assert!(
        findings[0]
            .message
            .contains("imports 13 internal modules (target 12, hard limit 20)")
    );
    let findings = check("dep9-hard-limit", fan_out_tree(21, "src/orchestrator.ts"));
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, Severity::Error);
    assert!(findings[0].message.contains("imports 21 internal modules"));
}
#[test]
fn flags_python_fan_out_over_target() {
    let mut files: Vec<(String, String)> = vec![("pkg/__init__.py".to_string(), String::new())];
    for index in 0..13 {
        files.push((format!("pkg/mod_{index}.py"), format!("V{index} = {index}\n")));
    }
    let imports = (0..13)
        .map(|index| format!("from pkg.mod_{index} import V{index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let total = (0..13).map(|index| format!("V{index}")).collect::<Vec<_>>().join(" + ");
    files.push((
        String::from("pkg/orchestrator.py"),
        format!("{imports}\nTOTAL = {total}\n"),
    ));
    let findings = check("dep9-python", files);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "pkg/orchestrator.py");
    assert_eq!(findings[0].severity, Severity::Error);
    assert!(findings[0].message.contains("imports 13 internal modules"));
}
#[test]
fn flags_unstable_hub() {
    let findings = check("dep9-unstable", hub_tree(5, 8, "hub"));
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/hub.ts");
    assert_eq!(findings[0].severity, Severity::Error);
    assert!(
        findings[0]
            .message
            .contains("unstable hub (8 importers, 5 internal imports)")
    );
}
#[test]
fn allows_checked_subsets_and_exempt_coupling_cases() {
    let subset = TempRepo::new("dep9-subset");
    let over = fan_out_tree(14, "src/orchestrator.ts");
    write_tree(subset.path(), &over);
    let findings = check_repo_paths(&subset, &["src/m0.ts"], CHECK.run);
    assert!(findings.is_empty());
    assert!(check("dep9-stable", hub_tree(5, 10, "hub")).is_empty());
    assert!(check("dep9-leaf", hub_tree(4, 10, "contract")).is_empty());
}
#[test]
fn skips_composition_roots_and_test_imports() {
    let mut files = modules(15, "m", "v");
    let exports = (0..15)
        .map(|index| format!("export {{ v{index} }} from './m{index}';"))
        .collect::<Vec<_>>()
        .join("\n");
    let imports = imports(15, "m", "v");
    files.push((String::from("src/index.ts"), format!("{exports}\n")));
    files.push((
        String::from("src/router.ts"),
        format!("{imports}\nexport const r = v0;\n"),
    ));
    files.push((
        String::from("src/App.tsx"),
        format!("{imports}\nexport const App = () => v0;\n"),
    ));
    assert!(check("dep9-skips", files).is_empty());
    let mut files = modules(15, "m", "v");
    let test_imports = (0..15)
        .map(|index| format!("import {{ v{index} }} from '../src/m{index}';"))
        .collect::<Vec<_>>()
        .join("\n");
    files.push((
        String::from("tests/all.test.ts"),
        format!("{test_imports}\nexport const ok = v0;\n"),
    ));
    assert!(check("dep9-test-imports", files).is_empty());
}
#[test]
fn excludes_intra_package_siblings() {
    let mut files: Vec<(String, String)> = (0..9)
        .map(|index| {
            (
                format!("src/shared/s{index}.ts"),
                format!("export const s{index} = {index};\n"),
            )
        })
        .collect();
    for index in 0..4 {
        files.push((
            format!("src/features/billing/h{index}.ts"),
            format!("export const h{index} = {index};\n"),
        ));
    }
    let external = (0..9)
        .map(|index| format!("import {{ s{index} }} from '../../shared/s{index}';"))
        .collect::<Vec<_>>()
        .join("\n");
    let local = (0..4)
        .map(|index| format!("import {{ h{index} }} from './h{index}';"))
        .collect::<Vec<_>>()
        .join("\n");
    files.push((
        String::from("src/features/billing/service.ts"),
        format!("{external}\n{local}\nexport const run = s0 + h0;\n"),
    ));
    assert!(check("dep9-nested", files).is_empty());
}
