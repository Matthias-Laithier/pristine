use super::super::python::clone::{decode_clone_record, extract_python_clone_blocks};
use super::super::python_dump::{
    body_statements, dump_statements, is_docstring_statement, named_children, signature_header, statement_nodes,
    text_of, walk_functions,
};
use super::super::rust::{extract_rust_clone_blocks, extract_rust_structural_blocks};
use super::super::script::clone::extract_script_clone_blocks;
use super::super::script::shapes::{long_script_functions_in_tree, serialize_body_key, table_for};
use super::super::script::structural::extract_script_structural_blocks;
use super::super::structural::{StructuralBody, decode_records};
use super::super::structural_clones::CHECK;
use super::support::{INVOICE_FN, ORDER_ARROW, READ_ONE, READ_TWO, SETTLE_BODY, SHORT_BODY, check_files, module, only};
use crate::syntax::{Language, ParsedFile, parse_tree};

const BODY: &str =
    "const total = order.total; const tax = total * 2; order.total = total; notify(order); save(order); return tax;";

fn script(text: &str) -> ParsedFile {
    ParsedFile::parse("a.ts".to_string(), Language::TypeScript, text.to_string(), false).expect("parse")
}

fn rust(text: &str) -> ParsedFile {
    ParsedFile::parse("a.rs".to_string(), Language::Rust, text.to_string(), false).expect("parse")
}

fn body_key(text: &str) -> String {
    let tree = parse_tree(Language::TypeScript, text.as_bytes()).expect("typescript parse");
    let table = table_for(Language::TypeScript);
    let longs = long_script_functions_in_tree(tree.root_node(), table);
    serialize_body_key(longs[0].1, text.as_bytes(), table)
}

fn script_structural(text: &str) -> Vec<StructuralBody> {
    decode_records("a.ts", &extract_script_structural_blocks(&script(text)))
}

fn rust_function(name: &str, parameter: &str, body: &str) -> String {
    format!("fn {name}({parameter}: &Invoice) -> u32 {body}\n")
}

fn dump_source(text: &str) -> String {
    let tree = parse_tree(Language::Python, text.as_bytes()).expect("python parse");
    dump_statements(text, &statement_nodes(tree.root_node()))
}

#[test]
fn python_dumps_ignore_layout_and_keep_signatures() {
    assert_eq!(dump_source("x = a + b\n"), dump_source("x = (a) + b  # note\n"));
    assert_eq!(dump_source("x = 'a'\n"), dump_source("x = \"a\"\n"));
    assert_ne!(dump_source("x = a + b\n"), dump_source("x = a - b\n"));
    assert_ne!(dump_source("x = a + b\n"), dump_source("y = a + b\n"));
    assert_ne!(dump_source("x = a.b\n"), dump_source("x = a.c\n"));
    let text = "async def f(a):\n    \"\"\"Doc.\"\"\"\n    return 1\n";
    let tree = parse_tree(Language::Python, text.as_bytes()).expect("python parse");
    let function = tree.root_node().named_child(0).expect("function");
    let first = named_children(function.child_by_field_name("body").expect("block"))[0];
    assert!(is_docstring_statement(text, first));
    assert_eq!(body_statements(text, function).len(), 1);
    assert_eq!(signature_header(function), "async:1:0:0:0:0");
    let plain = "def f(a, /, b, *args, c, **kw):\n    return 1\n";
    let plain_tree = parse_tree(Language::Python, plain.as_bytes()).expect("python parse");
    assert_eq!(
        signature_header(plain_tree.root_node().named_child(0).expect("function")),
        "sync:1:1:1:1:1"
    );
}

#[test]
fn python_dumps_skip_docstrings_protocol_bodies_and_short_clones() {
    let protocol = "class A(Protocol):\n    def m(self):\n        pass\n\nif flag:\n    def g():\n        pass\n";
    let protocol_tree = parse_tree(Language::Python, protocol.as_bytes()).expect("tree");
    let names: Vec<String> = walk_functions(protocol, protocol_tree.root_node(), None)
        .iter()
        .map(|function| text_of(protocol, function.definition.child_by_field_name("name").expect("name")).to_string())
        .collect();
    assert_eq!(names, vec!["g".to_string()]);
    let blocks = extract_python_clone_blocks(&module("settle", SETTLE_BODY));
    assert_eq!(blocks.len(), 1);
    assert!(!blocks[0].1.contains("Settle the order"));
    assert!(decode_clone_record(&blocks[0].1).is_some_and(|decoded| decoded.name == "settle"));
    assert!(extract_python_clone_blocks(&module("short", SHORT_BODY)).is_empty());
}

#[test]
fn comments_and_optional_semicolons_are_ignored_but_identifiers_are_not() {
    let plain = "function f(order) { const total = order.total; notify(order); save(order); audit(order); log(order); return total; }";
    let noisy = "function f(order) { const total = order.total; // note\n notify(order);\n save(order);\n audit(order);\n log(order);\n return total; }\n";
    assert_eq!(body_key(plain), body_key(noisy));
    assert_ne!(body_key(plain), body_key(&plain.replace("total", "sum")));
}

#[test]
fn statement_threshold_counts_nested_blocks() {
    let table = table_for(Language::TypeScript);
    let short = parse_tree(
        Language::TypeScript,
        b"function a(order) { if (order.open) { close(order); notify(order); } else { audit(order); } log(order); }",
    )
    .expect("tree");
    assert!(long_script_functions_in_tree(short.root_node(), table).is_empty());
    let extended = parse_tree(
        Language::TypeScript,
        b"function a(order) { if (order.open) { close(order); notify(order); } else { audit(order); } log(order); save(order); }",
    )
    .expect("tree");
    assert_eq!(long_script_functions_in_tree(extended.root_node(), table).len(), 1);
}

#[test]
fn functions_and_arrows_with_identical_trees_produce_equal_hashes() {
    let first = extract_script_clone_blocks(&script(&format!("export function settle(order) {{ {BODY} }}\n")));
    let second = extract_script_clone_blocks(&script(&format!("export const finish = (order) => {{ {BODY} }};\n")));
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_eq!(
        first[0].1.split_once(':').expect("hash").0,
        second[0].1.split_once(':').expect("hash").0
    );
    assert!(first[0].1.ends_with(":settle"));
    assert!(second[0].1.ends_with(":finish"));
    let renamed = format!("export function settle(order) {{ {} }}\n", BODY.replace("total", "sum"));
    assert_ne!(extract_script_clone_blocks(&script(&renamed))[0].1, first[0].1);
    assert!(extract_script_clone_blocks(&script("export function settle(order) { return order.total; }\n")).is_empty());
}

#[test]
fn script_structural_bindings_are_alpha_normalized() {
    let invoice = script_structural(INVOICE_FN);
    let order = script_structural(ORDER_ARROW);
    assert_eq!(invoice.len(), 1);
    assert_eq!(order.len(), 1);
    assert_eq!(invoice[0].structural_hash, order[0].structural_hash);
    assert_ne!(invoice[0].exact_hash, order[0].exact_hash);
    assert_eq!(invoice[0].bindings, vec!["total", "line", "invoice"]);
    assert_eq!(invoice[0].name, "settleInvoice");
}

#[test]
fn rust_identical_bodies_share_a_digest_and_survive_reformatting() {
    let body = "{\n        let mut total = 0;\n        for line in invoice.lines() {\n            if line.refunded() { continue; }\n            total += line.amount();\n        }\n        invoice.set_total(total);\n        audit(&invoice);\n        notify(&invoice);\n        total\n    }";
    let text = format!(
        "{}{}",
        rust_function("settle", "invoice", body),
        rust_function("finish", "invoice", body)
    );
    let blocks = extract_rust_clone_blocks(&rust(&text));
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0].0, "settle");
    assert_eq!(blocks[1].0, "finish");
    assert_eq!(blocks[0].2, blocks[1].2);
    let spaced = extract_rust_clone_blocks(&rust(&rust_function(
        "settle",
        "invoice",
        &body.replace("; ", ";\n        "),
    )));
    assert_eq!(blocks[0].2, spaced[0].2);
    let short = "{\n        let a = order.a();\n        log(a);\n        save(a);\n        a\n    }";
    assert!(extract_rust_clone_blocks(&rust(&rust_function("short", "invoice", short))).is_empty());
}

#[test]
fn rust_test_modules_are_exempt_and_structural_blocks_need_control_flow() {
    let body = "{\n        let mut total = 0;\n        for line in invoice.lines() {\n            if line.refunded() { continue; }\n            total += line.amount();\n        }\n        invoice.set_total(total);\n        audit(&invoice);\n        notify(&invoice);\n        total\n    }";
    let text = format!(
        "#[cfg(test)]\nmod tests {{\n    fn helper(invoice: &Invoice) -> u32 {body}\n}}\n#[test]\nfn top(invoice: &Invoice) -> u32 {body}\n#[cfg(not(test))]\nmod release {{\n    fn kept(invoice: &Invoice) -> u32 {body}\n}}\n"
    );
    let blocks = extract_rust_clone_blocks(&rust(&text));
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].0, "kept");
    let flat = "{\n        let a = order.a();\n        let b = order.b();\n        let c = order.c();\n        log(a);\n        save(b);\n        c\n    }";
    assert!(extract_rust_structural_blocks(&rust(&rust_function("settle", "order", flat))).is_empty());
    let invoice = extract_rust_structural_blocks(&rust(&rust_function("settle_invoice", "invoice", body)));
    let order_body = "{\n        let mut subtotal = 0;\n        for item in order.lines() {\n            if item.refunded() { continue; }\n            subtotal += item.amount();\n        }\n        order.set_total(subtotal);\n        audit(&order);\n        notify(&order);\n        subtotal\n    }";
    let order = extract_rust_structural_blocks(&rust(&rust_function("settle_order", "order", order_body)));
    assert_eq!(invoice.len(), 1);
    assert_eq!(invoice[0].4, 6);
    assert_eq!(invoice[0].2, order[0].2);
    assert_ne!(invoice[0].3, order[0].3);
}

#[test]
fn script_functions_and_arrows_match_structurally() {
    for suffix in ["js", "ts", "tsx", "mjs", "mts"] {
        let first = format!("invoice.{suffix}");
        let second = format!("orders.{suffix}");
        let findings = check_files(&CHECK, "str22-script", &[(&first, INVOICE_FN), (&second, ORDER_ARROW)]);
        let found = only(&findings, "STR-22");
        assert_eq!(found.path, first, "{suffix}");
        assert!(found.message.contains(&format!("settleOrder at {second}:1")));
        assert!(
            found
                .message
                .contains("renamed: total->subtotal, line->item, invoice->order")
        );
    }
    let findings = check_files(&CHECK, "script-catch", &[("a.ts", READ_ONE), ("b.ts", READ_TWO)]);
    let found = only(&findings, "STR-22");
    assert!(found.message.contains("error->err"));
    assert!(found.message.contains("filePath->targetPath"));
}
