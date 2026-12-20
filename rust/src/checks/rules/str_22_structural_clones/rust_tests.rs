use crate::checks::core::clones_and_types::tests::support::{check_files, only};

use super::CHECK;

#[test]
fn rust_shorthand_fields_preserve_their_keys() {
    let first = "fn send(alpha: u32) -> Data {
        if alpha == 0 { return Data::default(); }
        validate(alpha);
        record(alpha);
        track(alpha);
        notify(alpha);
        Data { alpha, ..Data::default() }
    }";
    let other = first.replace("alpha", "beta");
    let findings = check_files(&CHECK, "rust-keys", &[("a.rs", first), ("b.rs", &other)]);
    assert!(findings.is_empty());
}

#[test]
fn rust_flat_clones_require_eight_statements() {
    for count in [7, 8] {
        let calls: String = (0..count)
            .map(|index| format!("    record(item, {index});\n"))
            .collect();
        let first = format!("fn send(item: u32) {{\n{calls}}}\n");
        let other = first.replace("item", "value").replace("send", "save");
        let findings = check_files(&CHECK, "rust-flat", &[("a.rs", &first), ("b.rs", &other)]);
        assert_eq!(findings.len(), usize::from(count == 8));
    }
}

#[test]
fn rust_functions_match_structurally() {
    const INVOICE: &str = "{\n    let mut total = 0;\n    for line in invoice.lines() {\n        if line.refunded() { continue; }\n        total += line.amount();\n    }\n    invoice.set_total(total);\n    audit(&invoice);\n    notify(&invoice);\n    total\n}";
    const ORDER: &str = "{\n    let mut subtotal = 0;\n    for item in order.lines() {\n        if item.refunded() { continue; }\n        subtotal += item.amount();\n    }\n    order.set_total(subtotal);\n    audit(&order);\n    notify(&order);\n    subtotal\n}";
    let invoices = format!("fn settle(invoice: &Invoice) -> u32 {}\n", INVOICE);
    let orders = format!("fn finish(order: &Order) -> u32 {}\n", ORDER);
    let findings = check_files(
        &CHECK,
        "str22-rust",
        &[("invoices.rs", &invoices), ("orders.rs", &orders)],
    );
    let found = only(&findings, "STR-22");
    assert_eq!(found.path, "invoices.rs");
    assert!(found.message.contains("finish at orders.rs:1"));
}
