mod rules;
use crate::checks::boundaries::frontend_a::common::{
    LazySet, Names, TS_LANGUAGES, callee_text, check_finding, is_eligible, lazy_set, text_of, unwrap_parens,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, named_children};
use rules::{ZodSchema, declared_type_shapes, matching_schema, schema_from_declarator};
use tree_sitter::Node;
const CHECK_ID: &str = "STR-16";
const ZOD_COUPLED_MARKERS: &[&str] = &["z.ZodType", "ZodType", "z.ZodSchema", "ZodSchema"];
const ZOD_DERIVED_MARKERS: &[&str] = &["z.infer", "z.input", "z.output"];
const NON_DATA_MEMBER_KINDS: &[&str] = &["method_signature", "call_signature", "index_signature"];

const SCHEMA_SUFFIXES: &[&str] = &["Schema", "schema"];
const PROPS_SUFFIX: &str = "Props";
const MIN_STEM_SHARED_KEYS: usize = 2;
const MIN_EXACT_MATCH_KEYS: usize = 3;
const LITERAL_KEY_KINDS: &[&str] = &["property_identifier", "shorthand_property_identifier", "number"];

static KEY_PRESERVING_METHODS: LazySet =
    lazy_set!("strict passthrough strip readonly nullable optional describe brand refine superRefine default catch");
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Zod and TypeScript Schema-Type Duplication",
    summary: concat!(
        "TypeScript interfaces and object type aliases duplicating a same-file z.object() schema (matching normalized name stem with 2+ shared keys, or exact 3+ key match). Schemas coupled via z.ZodType/z.ZodSchema, z.infer/input/output aliases, ",
        "*Props types, tests, and .d.ts files are exempt.",
    ),
    languages: CheckLanguages::TypeScriptOnly,
    run: check_zod_type_drift,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
fn normalize_stem(name: &str) -> String {
    for suffix in SCHEMA_SUFFIXES {
        if let Some(stem) = name.strip_suffix(suffix) {
            return stem.to_lowercase();
        }
    }
    name.to_lowercase()
}

fn literal_key<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> Option<&'a str> {
    let node = node?;
    let text = parsed.node_text(node);
    if text.is_empty() {
        return None;
    }
    if LITERAL_KEY_KINDS.contains(&node.kind()) {
        return Some(text);
    }
    if node.kind() == "string" {
        let stripped = text.trim_matches(['"', '\'']);
        return (!stripped.is_empty()).then_some(stripped);
    }
    None
}
fn drift_finding<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    name: &str,
    keys: &Names<'a>,
    schemas: &[ZodSchema<'a>],
) -> Option<Finding> {
    let schema = matching_schema(name, keys, schemas)?;
    Some(check_finding!(
        parsed,
        node,
        Severity::Error,
        format!(
            "duplicates Zod schema '{}'; derive the type with 'type {name} = z.infer<typeof {}>'",
            schema.name, schema.name
        )
    ))
}

pub fn check_zod_type_drift(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_eligible(parsed, TS_LANGUAGES, true) {
        return Vec::new();
    }
    let text = &parsed.text;
    if !text.contains("const")
        || !text.contains("object")
        || !text.contains('z')
        || !(text.contains("interface") || text.contains("type"))
    {
        return Vec::new();
    }
    let schemas: Vec<ZodSchema<'_>> = parsed
        .nodes_of(&["variable_declarator"])
        .into_iter()
        .filter_map(|decl| schema_from_declarator(parsed, decl))
        .collect();
    if schemas.is_empty() {
        return Vec::new();
    }
    declared_type_shapes(parsed)
        .into_iter()
        .filter_map(|(node, name, keys)| drift_finding(parsed, node, name, &keys, &schemas))
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::{E, lines, parse};
    use crate::checks::boundaries::frontend_a::common::{test_cases, test_empty_cases};
    use crate::syntax::Language;

    fn run(path: &str, source: &str, language: Language) -> Vec<Finding> {
        check_zod_type_drift(&parse(path, language, source))
    }
    test_cases! {
    source, findings;
        flags_stem_matched_interface_and_object_type_alias => (|source: &str| run("src/models.ts", source, Language::TypeScript), concat!(
            "import { z } from 'zod';\nexport const UserSchema = z.object({ id: z.string(), email: z.string(), name: z.string() });\nexport interface User { id: string; email: string; role?: string; }\nconst orderSchema = z.object({ total: z.number(), currency: z",
            ".string() }).strict();\nexport type Order = { total: number; currency: string };\n",
            ), [(3, E), (5, E)], {
            assert_eq!(
                        findings[0].message,
                        "duplicates Zod schema 'UserSchema'; derive the type with 'type User = z.infer<typeof UserSchema>'"
                    );
            assert_eq!(
                        findings[1].message,
                        "duplicates Zod schema 'orderSchema'; derive the type with 'type Order = z.infer<typeof orderSchema>'"
                    );
        }),
        checks_tsx_and_exempts_tests_declarations_and_js => (|source: &str| run("src/Form.tsx", source, Language::Tsx), "import { z } from 'zod';\nconst FormSchema = z.object({ email: z.string(), password: z.string() });\ninterface Form { email: string; password: string; }\n", [(3, E)], {
            assert!(run("src/Form.test.ts", source, Language::TypeScript).is_empty());
            assert!(run("src/Form.d.ts", source, Language::TypeScript).is_empty());
            assert!(
                        run(
                            "src/form.js",
                            "const FormSchema = z.object({ a: 1, b: 2 });",
                            Language::JavaScript
                        )
                        .is_empty()
                    );
        }),
        handles_multiline_zod_and_exempts_extends_methods_and_index_signatures => (|source: &str| run("src/multi.ts", source, Language::TypeScript), concat!(
            "import { z, ZodSchema } from 'zod';\nexport const MultiSchema = z\n  .object({ id: z.string(), email: z.string() });\nexport interface Multi { id: string; email: string; }\nexport interface Coupled { id: string; email: string; role: string; }\nexport",
            " const CoupledSchema: ZodSchema<Coupled> = z.object({ id: z.string(), email: z.string(), role: z.string() });\nexport interface SubMulti extends Coupled { id: string; email: string; }\nexport interface MultiService { id: string; email: string; save()",
            ": void; }\nexport type MultiIndex = { id: string; email: string; [key: string]: string };\n",
            ), [(4, E)]),
    }

    #[test]
    fn flags_exact_three_key_match_with_different_name() {
        let source = "import { z } from 'zod';\nconst PayloadSchema = z.object({ id: z.string(), email: z.string(), role: z.string() });\nexport interface AccountRecord { id: string; email: string; role: string; }\nexport interface SmallRecord { id: string; email: string; }\n";
        let findings = run("src/account.ts", source, Language::TypeScript);
        assert_eq!(lines(&findings), [(3, E)]);
        assert!(findings[0].message.contains("PayloadSchema"));
    }
    test_empty_cases! {
        exempts_coupled_schemas_derived_types_and_props => (|source: &str| run("src/items.ts", source, Language::TypeScript), concat!(
            "import { z } from 'zod';\nexport interface Coupled { a: string; b: number; c: boolean; }\nexport const CoupledSchema: z.ZodType<Coupled> = z.object({ a: z.string(), b: z.number(), c: z.boolean() });\nexport interface Sat { x: string; y: number; z: bo",
            "olean; }\nexport const SatSchema = z.object({ x: z.string(), y: z.number(), z: z.boolean() }) satisfies z.ZodType<Sat>;\nexport const ItemSchema = z.object({ id: z.string(), title: z.string(), price: z.number() });\nexport type Item = z.infer<typeof ",
            "ItemSchema>;\nexport type ItemIn = z.input<typeof ItemSchema>;\nexport type ItemOut = z.output<typeof ItemSchema>;\nexport interface ItemProps { id: string; title: string; price: number; }\n",
            )),
        ignores_spread_schemas_for_exact_matching => (|source: &str| run("src/wide.ts", source, Language::TypeScript), "import { z } from 'zod';\nconst WideSchema = z.object({ a: z.string(), b: z.string(), ...extra });\ninterface Other { a: string; b: string; }\n"),
    }
}
