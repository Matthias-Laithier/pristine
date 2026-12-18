use super::*;
use crate::clients::test_support::typescript as parse;

fn modules(text: &str) -> Vec<String> {
    script_import_modules(&parse("a.ts", text), None)
        .into_iter()
        .map(|(module, _)| module)
        .collect()
}

#[test]
fn named_and_default_imports_resolve_to_used_exports() {
    assert_eq!(
        modules("import { Client } from 'httpx';\nnew Client();\n"),
        vec!["httpx/Client"]
    );
    assert_eq!(modules("import axios from 'axios';\naxios.get('/x');\n"), vec!["axios"]);
}

#[test]
fn namespace_imports_resolve_to_the_module() {
    assert_eq!(
        modules("import * as undici from 'undici';\nundici.request('/x');\n"),
        vec!["undici"]
    );
}

#[test]
fn unused_and_type_only_imports_are_ignored() {
    assert!(modules("import { Client } from 'httpx';\n").is_empty());
    assert!(modules("import type { Client } from 'httpx';\nnew Client();\n").is_empty());
}

#[test]
fn require_and_import_calls_count_as_loads() {
    assert_eq!(
        modules("const axios = require('axios');\naxios.get('/x');\n"),
        vec!["axios"]
    );
    assert_eq!(
        modules("const { Client } = require('undici');\nnew Client();\n"),
        vec!["undici"]
    );
    assert!(modules("const unused = require('undici');\n").is_empty());
}

#[test]
fn throw_statements_do_not_count_as_usage() {
    assert!(modules("import { Error } from 'httpx';\nthrow new Error('x');\n").is_empty());
}

#[test]
fn package_matching_supports_scoped_packages() {
    let parsed = parse(
        "a.ts",
        "import { S3Client } from '@aws-sdk/client-s3';\nnew S3Client({});\n",
    );
    let packages: FxHashSet<String> = ["@aws-sdk".to_string()].into_iter().collect();
    assert_eq!(
        script_import_modules(&parsed, Some(&packages)),
        vec![("@aws-sdk/client-s3/S3Client".to_string(), 1)]
    );
}
