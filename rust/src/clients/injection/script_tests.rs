use super::*;
use crate::clients::test_support::typescript as parse;

#[test]
fn generics_are_unwrapped_and_nested_classes_stop_receiver_ownership() {
    let source = concat!(
        "import type { RedisClientType } from 'redis';\n",
        "export function run(client: RedisClientType<Modules>) {\n  return client.get('k');\n}\n",
        "export class Outer {\n  private client!: RedisClientType<Modules>;\n  makeInner() {\n",
        "    return class Inner {\n      run() { return this.client.get('k'); }\n    };\n  }\n}\n",
    );
    let parsed = parse("redis.ts", source);
    assert_eq!(
        script_injected_clients(&parsed),
        vec![("redis/RedisClientType".to_string(), 2)]
    );
}

#[test]
fn class_field_injection_matches_this_calls() {
    let source = "import type { RedisClientType } from 'redis';\nexport class Outer {\n  private client!: RedisClientType<Modules>;\n  run() { return this.client.get('k'); }\n}\n";
    let parsed = parse("redis.ts", source);
    assert_eq!(
        script_injected_clients(&parsed),
        vec![("redis/RedisClientType".to_string(), 3)]
    );
}

#[test]
fn parameter_properties_inject_receiver_paths() {
    let source = "import type { RedisClientType } from 'redis';\nexport class Outer {\n  constructor(private readonly client: RedisClientType<Modules>) {}\n  run() { return this.client.get('k'); }\n}\n";
    let parsed = parse("redis.ts", source);
    let found = script_injected_clients(&parsed);
    assert!(
        found
            .iter()
            .any(|(client, line)| client == "redis/RedisClientType" && *line == 3)
    );
}

#[test]
fn namespace_imports_qualify_nested_types() {
    let source = "import * as redis from 'redis';\nexport function run(client: redis.RedisClientType) {\n  return client.get('k');\n}\n";
    let parsed = parse("redis.ts", source);
    assert_eq!(
        script_injected_clients(&parsed),
        vec![("redis/RedisClientType".to_string(), 2)]
    );
}

#[test]
fn deep_union_annotations_are_iterative() {
    let depth = 1500;
    let union = std::iter::repeat_n("number", depth)
        .chain(std::iter::once("RedisClientType"))
        .collect::<Vec<_>>()
        .join(" | ");
    let source = format!(
        "import type {{ RedisClientType }} from 'redis';\nexport function f(c: {union}) {{ return c.get('k'); }}\n"
    );
    let parsed = parse("deep_client.ts", &source);
    assert_eq!(
        script_injected_clients(&parsed),
        vec![("redis/RedisClientType".to_string(), 2)]
    );
}

#[test]
fn unrelated_types_are_ignored() {
    let parsed = parse("a.ts", "export function run(value: number) { return value; }\n");
    assert!(script_injected_clients(&parsed).is_empty());
}

#[test]
fn type_names_unwrap_union_and_generic_names() {
    let parsed = parse("a.ts", "const value: RedisClientType<Modules> | null = source;\n");
    let annotation = parsed.nodes_of(&["type_annotation"])[0];
    assert_eq!(type_names(&parsed, annotation), vec!["RedisClientType".to_string()]);
}
