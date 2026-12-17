//! STR-16: Zod schema / TypeScript type duplication.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::{TS_LANGUAGES, callee_text, is_eligible, text_of, unwrap_parens};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

const CHECK_ID: &str = "STR-16";
const ZOD_COUPLED_MARKERS: &[&str] = &["z.ZodType", "ZodType", "z.ZodSchema", "ZodSchema"];
const ZOD_DERIVED_MARKERS: &[&str] = &["z.infer", "z.input", "z.output"];
const NON_DATA_MEMBER_KINDS: &[&str] = &["method_signature", "call_signature", "index_signature"];
const KEY_PRESERVING_METHODS: &[&str] = &[
    "strict",
    "passthrough",
    "strip",
    "readonly",
    "nullable",
    "optional",
    "describe",
    "brand",
    "refine",
    "superRefine",
    "default",
    "catch",
];
const SCHEMA_SUFFIXES: &[&str] = &["Schema", "schema"];
const PROPS_SUFFIX: &str = "Props";
const MIN_STEM_SHARED_KEYS: usize = 2;
const MIN_EXACT_MATCH_KEYS: usize = 3;
const LITERAL_KEY_KINDS: &[&str] = &["property_identifier", "shorthand_property_identifier", "number"];

struct ZodSchema<'a> {
    name: &'a str,
    stem: String,
    keys: FxHashSet<&'a str>,
    has_spread: bool,
}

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

fn entry_key<'a>(parsed: &'a ParsedFile, child: Node<'_>) -> Option<&'a str> {
    if child.kind() == "pair" {
        return literal_key(parsed, child.child_by_field_name("key"));
    }
    if child.kind() == "shorthand_property_identifier" {
        return literal_key(parsed, Some(child));
    }
    None
}

fn object_literal_keys<'a>(parsed: &'a ParsedFile, object: Node<'_>) -> (FxHashSet<&'a str>, bool) {
    let mut keys = FxHashSet::default();
    let mut has_spread = false;
    for child in named_children(object) {
        if let Some(key) = entry_key(parsed, child) {
            keys.insert(key);
        }
        if child.kind() == "spread_element" {
            has_spread = true;
        }
    }
    (keys, has_spread)
}

fn has_marker(parsed: &ParsedFile, node: Option<Node<'_>>, markers: &[&str]) -> bool {
    let text = text_of(parsed, node);
    markers.iter().any(|marker| text.contains(marker))
}

fn is_zod_coupled(parsed: &ParsedFile, decl: Node<'_>, value: Node<'_>) -> bool {
    let satisfied = if value.kind() == "satisfies_expression" && value.named_child_count() > 1 {
        value.named_child(1)
    } else {
        None
    };
    has_marker(parsed, decl.child_by_field_name("type"), ZOD_COUPLED_MARKERS)
        || has_marker(parsed, satisfied, ZOD_COUPLED_MARKERS)
}

fn unwrap_zod_object<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    let mut current = unwrap_parens(Some(node));
    while let Some(found) = current {
        if found.kind() != "call_expression" {
            return None;
        }
        if callee_text(parsed, found) == "z.object" {
            let first = found
                .child_by_field_name("arguments")
                .filter(|args| args.named_child_count() > 0)
                .and_then(|args| args.named_child(0));
            return first.filter(|object| object.kind() == "object");
        }
        let function = found.child_by_field_name("function")?;
        if function.kind() != "member_expression" {
            return None;
        }
        let property = text_of(parsed, function.child_by_field_name("property"));
        if !KEY_PRESERVING_METHODS.contains(&property) {
            return None;
        }
        current = Some(function.child_by_field_name("object")?);
    }
    None
}

fn is_const_declarator(decl: Node<'_>) -> bool {
    let Some(parent) = decl.parent() else {
        return false;
    };
    parent.kind() == "lexical_declaration" && {
        let mut cursor = parent.walk();
        parent.children(&mut cursor).any(|child| child.kind() == "const")
    }
}

fn schema_from_declarator<'a>(parsed: &'a ParsedFile, decl: Node<'a>) -> Option<ZodSchema<'a>> {
    if !is_const_declarator(decl) {
        return None;
    }
    let name_node = decl.child_by_field_name("name")?;
    let value = decl.child_by_field_name("value")?;
    if name_node.kind() != "identifier" || is_zod_coupled(parsed, decl, value) {
        return None;
    }
    let object = unwrap_zod_object(parsed, value)?;
    let name = parsed.node_text(name_node);
    let (keys, has_spread) = object_literal_keys(parsed, object);
    if name.is_empty() || keys.is_empty() {
        return None;
    }
    Some(ZodSchema {
        name,
        stem: normalize_stem(name),
        keys,
        has_spread,
    })
}

fn type_property_keys<'a>(parsed: &'a ParsedFile, body: Node<'_>) -> FxHashSet<&'a str> {
    let mut keys = FxHashSet::default();
    for child in named_children(body) {
        if NON_DATA_MEMBER_KINDS.contains(&child.kind()) {
            return FxHashSet::default();
        }
        if child.kind() == "property_signature"
            && let Some(key) = literal_key(parsed, child.child_by_field_name("name"))
        {
            keys.insert(key);
        }
    }
    keys
}

fn has_extends(interface: Node<'_>) -> bool {
    named_children(interface)
        .iter()
        .any(|child| child.kind() == "extends_type_clause")
}

type DeclaredShape<'a> = (Node<'a>, &'a str, FxHashSet<&'a str>);

fn declared_type_shapes<'a>(parsed: &'a ParsedFile) -> Vec<DeclaredShape<'a>> {
    let mut shapes = Vec::new();
    for interface in parsed.nodes_of(&["interface_declaration"]) {
        let name = text_of(parsed, interface.child_by_field_name("name"));
        if name.is_empty() || name.ends_with(PROPS_SUFFIX) || has_extends(interface) {
            continue;
        }
        let Some(body) = interface.child_by_field_name("body") else {
            continue;
        };
        let keys = type_property_keys(parsed, body);
        if !keys.is_empty() {
            shapes.push((interface, name, keys));
        }
    }
    for alias in parsed.nodes_of(&["type_alias_declaration"]) {
        let name = text_of(parsed, alias.child_by_field_name("name"));
        if name.is_empty() || name.ends_with(PROPS_SUFFIX) {
            continue;
        }
        let Some(value) = alias.child_by_field_name("value") else {
            continue;
        };
        if value.kind() != "object_type" || has_marker(parsed, Some(value), ZOD_DERIVED_MARKERS) {
            continue;
        }
        let keys = type_property_keys(parsed, value);
        if !keys.is_empty() {
            shapes.push((alias, name, keys));
        }
    }
    shapes
}

fn matching_schema<'a, 'text>(
    name: &str,
    keys: &FxHashSet<&'text str>,
    schemas: &'a [ZodSchema<'text>],
) -> Option<&'a ZodSchema<'text>> {
    let type_stem = normalize_stem(name);
    schemas.iter().find(|schema| {
        let stem_match = !schema.stem.is_empty()
            && type_stem == schema.stem
            && keys.intersection(&schema.keys).count() >= MIN_STEM_SHARED_KEYS;
        let exact_match = !schema.has_spread && keys.len() >= MIN_EXACT_MATCH_KEYS && keys == &schema.keys;
        stem_match || exact_match
    })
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
    let mut findings = Vec::new();
    for (node, name, keys) in declared_type_shapes(parsed) {
        if let Some(schema) = matching_schema(name, &keys, &schemas) {
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Error,
                format!(
                    "duplicates Zod schema '{}'; derive the type with 'type {name} = z.infer<typeof {}>'",
                    schema.name, schema.name
                ),
            ));
        }
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Zod and TypeScript Schema-Type Duplication",
    summary: "TypeScript interfaces and object type aliases duplicating a same-file z.object() schema (matching normalized name stem with 2+ shared keys, or exact 3+ key match). Schemas coupled via z.ZodType/z.ZodSchema, z.infer/input/output aliases, *Props types, tests, and .d.ts files are exempt.",
    languages: CheckLanguages::ScriptOnly,
    run: check_zod_type_drift,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::parse;
    use crate::syntax::Language;

    fn run(path: &str, source: &str, language: Language) -> Vec<Finding> {
        check_zod_type_drift(&parse(path, language, source))
    }

    fn lines_and_severities(findings: &[Finding]) -> Vec<(usize, Severity)> {
        findings
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn flags_stem_matched_interface_and_object_type_alias() {
        let source = "import { z } from 'zod';\nexport const UserSchema = z.object({ id: z.string(), email: z.string(), name: z.string() });\nexport interface User { id: string; email: string; role?: string; }\nconst orderSchema = z.object({ total: z.number(), currency: z.string() }).strict();\nexport type Order = { total: number; currency: string };\n";
        let findings = run("src/models.ts", source, Language::TypeScript);
        assert_eq!(
            lines_and_severities(&findings),
            [(3, Severity::Error), (5, Severity::Error)]
        );
        assert_eq!(
            findings[0].message,
            "duplicates Zod schema 'UserSchema'; derive the type with 'type User = z.infer<typeof UserSchema>'"
        );
        assert_eq!(
            findings[1].message,
            "duplicates Zod schema 'orderSchema'; derive the type with 'type Order = z.infer<typeof orderSchema>'"
        );
    }

    #[test]
    fn flags_exact_three_key_match_with_different_name() {
        let source = "import { z } from 'zod';\nconst PayloadSchema = z.object({ id: z.string(), email: z.string(), role: z.string() });\nexport interface AccountRecord { id: string; email: string; role: string; }\nexport interface SmallRecord { id: string; email: string; }\n";
        let findings = run("src/account.ts", source, Language::TypeScript);
        assert_eq!(lines_and_severities(&findings), [(3, Severity::Error)]);
        assert!(findings[0].message.contains("PayloadSchema"));
    }

    #[test]
    fn exempts_coupled_schemas_derived_types_and_props() {
        let source = "import { z } from 'zod';\nexport interface Coupled { a: string; b: number; c: boolean; }\nexport const CoupledSchema: z.ZodType<Coupled> = z.object({ a: z.string(), b: z.number(), c: z.boolean() });\nexport interface Sat { x: string; y: number; z: boolean; }\nexport const SatSchema = z.object({ x: z.string(), y: z.number(), z: z.boolean() }) satisfies z.ZodType<Sat>;\nexport const ItemSchema = z.object({ id: z.string(), title: z.string(), price: z.number() });\nexport type Item = z.infer<typeof ItemSchema>;\nexport type ItemIn = z.input<typeof ItemSchema>;\nexport type ItemOut = z.output<typeof ItemSchema>;\nexport interface ItemProps { id: string; title: string; price: number; }\n";
        assert!(run("src/items.ts", source, Language::TypeScript).is_empty());
    }

    #[test]
    fn checks_tsx_and_exempts_tests_declarations_and_js() {
        let source = "import { z } from 'zod';\nconst FormSchema = z.object({ email: z.string(), password: z.string() });\ninterface Form { email: string; password: string; }\n";
        assert_eq!(
            lines_and_severities(&run("src/Form.tsx", source, Language::Tsx)),
            [(3, Severity::Error)]
        );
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
    }

    #[test]
    fn handles_multiline_zod_and_exempts_extends_methods_and_index_signatures() {
        let source = "import { z, ZodSchema } from 'zod';\nexport const MultiSchema = z\n  .object({ id: z.string(), email: z.string() });\nexport interface Multi { id: string; email: string; }\nexport interface Coupled { id: string; email: string; role: string; }\nexport const CoupledSchema: ZodSchema<Coupled> = z.object({ id: z.string(), email: z.string(), role: z.string() });\nexport interface SubMulti extends Coupled { id: string; email: string; }\nexport interface MultiService { id: string; email: string; save(): void; }\nexport type MultiIndex = { id: string; email: string; [key: string]: string };\n";
        let findings = run("src/multi.ts", source, Language::TypeScript);
        assert_eq!(lines_and_severities(&findings), [(4, Severity::Error)]);
    }

    #[test]
    fn ignores_spread_schemas_for_exact_matching() {
        let source = "import { z } from 'zod';\nconst WideSchema = z.object({ a: z.string(), b: z.string(), ...extra });\ninterface Other { a: string; b: string; }\n";
        assert!(run("src/wide.ts", source, Language::TypeScript).is_empty());
    }
}
