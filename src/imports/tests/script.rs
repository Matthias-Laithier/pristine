use super::TempDir;
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::script_imports::edges::read_script_edges;
use crate::imports::script_imports::specifiers::{
    encode_script_named_imports, raw_script_specifiers, script_external_imports,
};
use crate::imports::script_imports::tsconfig::alias_targets;
use crate::imports::script_imports::tsconfig_loader::dir_ts_config;

fn sources(pairs: &[(&str, &str)]) -> Vec<SourceFile> {
    pairs.iter().map(|(path, text)| SourceFile::new(*path, *text)).collect()
}

fn edge_pairs(edges: &[ImportEdge]) -> Vec<(&str, &str)> {
    edges
        .iter()
        .map(|edge| (edge.source.as_str(), edge.target.as_str()))
        .collect()
}

fn specs(text: &str) -> Vec<String> {
    raw_script_specifiers(text)
        .into_iter()
        .map(|(specifier, _)| specifier)
        .collect()
}

fn fixture(label: &str) -> TempDir {
    let dir = TempDir::new(label);
    dir.write(
        "tsconfig.base.json",
        r#"{"compilerOptions": {"paths": {"@old/*": ["legacy/*"]}}}"#,
    );
    dir.write(
        "tsconfig.json",
        r#"{"extends": "./tsconfig.base.json", "compilerOptions": {"paths": {"*": ["fallback/*"], "@/*": ["src/*"], "@/ui/*": ["src/design/*"], "@/ui/btn": ["src/special/button"]}}}"#,
    );
    dir
}

#[test]
fn resolves_relative_edges() {
    let files = sources(&[
        ("src/app.ts", "import './util';\nimport './pkg';\n"),
        ("src/util.ts", "export const u = 1;\n"),
        ("src/pkg/index.ts", "export const p = 1;\n"),
    ]);
    assert_eq!(
        edge_pairs(&read_script_edges(&files, None)),
        vec![("src/app.ts", "src/util.ts"), ("src/app.ts", "src/pkg/index.ts")]
    );
}

#[test]
fn specifier_scanning_and_runtime_type_filters() {
    let source = "import a from 'pkg-a';\nimport { b, c as d } from \"pkg-b\";\nexport * from 'pkg-c';\nconst x = require('pkg-d');\n";
    assert_eq!(specs(source), vec!["pkg-a", "pkg-b", "pkg-c", "pkg-d"]);
    assert_eq!(
        raw_script_specifiers("\n\nimport a from 'first';\n\nrequire('second');\n"),
        vec![("first".to_string(), 3), ("second".to_string(), 5)]
    );
    let source = "import type { Foo } from 'react';\nimport { type A, type B } from 'type-only-pkg';\nimport { type A, B } from 'mixed-pkg';\nimport type from 'default-type-pkg';\nimport { type as myType } from 'aliased-type-pkg';\n";
    let runtime: Vec<String> = script_external_imports(source, true)
        .into_iter()
        .map(|(specifier, _)| specifier)
        .collect();
    assert_eq!(runtime, vec!["mixed-pkg", "default-type-pkg", "aliased-type-pkg"]);
    let source = "import { Alpha, Beta } from './a';\nimport './side';\nimport { Gamma } from './c';\n";
    assert_eq!(encode_script_named_imports(source, None), "\n1:Alpha,Beta\n3:Gamma\n");
    let source = "export const a = 1\n".repeat(4000);
    let started = std::time::Instant::now();
    assert!(script_external_imports(&source, false).is_empty());
    assert!(started.elapsed().as_secs_f64() < 1.0);
}

#[test]
fn extends_and_aliases() {
    let dir = fixture("extends");
    let config = dir_ts_config(&dir.0).expect("config");
    assert_eq!(config.rules.len(), 4);
    assert!(!config.rules.iter().any(|rule| rule.pattern == "@old/*"));
    let cwd = dir.path();
    assert_eq!(alias_targets("@old/foo", &config, Some(&cwd))[0], "fallback/@old/foo");
    assert_eq!(alias_targets("@/ui/btn", &config, Some(&cwd))[0], "src/special/button");
    assert_eq!(alias_targets("@/ui/card", &config, Some(&cwd))[0], "src/design/card");
}
