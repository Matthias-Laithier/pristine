use super::check_parameter_mutation;
use crate::checks::composition::oop_and_imports::test_support::{lines, parse};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::Language;

fn mutation(path: &str, source: &str, language: Language) -> Vec<Finding> {
    check_parameter_mutation(&parse(path, source, language))
}

#[test]
fn reports_python_item_and_collection_mutations() {
    for source in [
        "def mark_paid(order, paid_at):\n    order['paid_at'] = paid_at\n",
        "def apply_discount(order, cents):\n    order['total'] -= cents\n",
        "def tag(spec, name):\n    spec['tags'][name] = True\n",
        "def drop(order, key):\n    del order[key]\n",
        "def queue(pending: list[str], name: str) -> None:\n    pending.append(name)\n",
        "def queue(pending: dict[str, int] | None, name):\n    pending.pop(name)\n",
    ] {
        let found = mutation("orders.py", source, Language::Python);
        assert_eq!(lines(&found), [2], "{source}");
        assert_eq!(found[0].severity, Severity::Warning);
    }
}

#[test]
fn keeps_rebound_callback_and_unproven_python_mutations() {
    for source in [
        "def mark(order):\n    order = dict(order)\n    order['paid'] = True\n    return order\n",
        "def stamp(headers):\n    headers['at'] = 1\n\n\nsignal.connect(stamp)\n",
        "def queue(pending, name):\n    pending.append(name)\n",
        "def save(session: Session, row):\n    session.add(row)\n",
        "def cache(blocks, slots, values):\n    blocks[slots // 16, :, slots % 16] = values\n",
    ] {
        assert!(mutation("orders.py", source, Language::Python).is_empty(), "{source}");
    }
}

#[test]
fn reports_each_python_parameter_once() {
    let source = "def merge(target, issues: list):\n    target['a'] = 1\n    target['b'] = 2\n    issues.append(3)\n";
    let found = mutation("orders.py", source, Language::Python);
    assert_eq!(lines(&found), [2, 4]);
}

#[test]
fn reports_typed_script_mutations() {
    for source in [
        "export function mark(order: {paid: boolean}) {\n  order.paid = true;\n}",
        "const queue = (items: number[]) => {\n  items.push(1);\n};",
        "function queue(items: Array<number>) {\n  items[0] += 1;\n}",
        "function index(items: Map<string, number>) {\n  items.set('a', 1);\n}",
        "function remove(items: Record<string, number>) {\n  delete items.a;\n}",
        "function clear(items: number[] | null) {\n  items?.pop();\n}",
    ] {
        let found = mutation("orders.ts", source, Language::TypeScript);
        assert_eq!(found.len(), 1, "{source}: {found:?}");
        assert_eq!(found[0].line, 2, "{source}");
    }
}

#[test]
fn keeps_script_callbacks_rebinding_and_shadowed_types() {
    for source in [
        "export function mark(order: {paid: boolean}) {\n  order.paid = true;\n}\nsubscribe(mark);",
        "export function mark(order: {paid: boolean}) {\n  order = {paid: false}; order.paid = true;\n}",
        "function queue(items: ReadonlyArray<number>) { items.push(1); }",
        "type Array<T> = Custom<T>; function queue(items: Array<number>) { items.push(1); }",
        "function queue(items: number[] | Service) { items.push(1); }",
    ] {
        assert!(
            mutation("orders.ts", source, Language::TypeScript).is_empty(),
            "{source}"
        );
    }
}

#[test]
fn builtin_array_reference_does_not_shadow_type() {
    let source = "function queue(items: Array<number>) { items.push(1); } const empty = Array.from([]);";
    assert_eq!(mutation("orders.ts", source, Language::TypeScript).len(), 1);
}
