use super::parsing::expect_model as check;

const CONSTRUCTOR_ALIASES: &str = r#"import {OpenAI as ModelClient} from "openai";
const client = new ModelClient();
function unrelated() { const client = renderer; }
function generate() {
    client.create({model: "custom-model"});
    { const client = renderer; client.create({model: "invoice", temperature: 0.2}); }
    { const ModelClient = Renderer; const other = new ModelClient(); other.create({model: "invoice"}); }
    client.create({model: "custom-model"});
}
function render(client) { client.create({model: "invoice"}); }
"#;
const TYPE_NAMES: &str = r#"import type OpenAI from "openai";
function unrelated(client: OpenAI) { client.create({model: "custom-model"}); }
function render(client) { client.create({model: "invoice"}); }
function generic<OpenAI>(client: OpenAI) { client.create({model: "invoice"}); }
function local() {
    type OpenAI = Renderer;
    const client: OpenAI = renderer;
    client.create({model: "invoice"});
}
"#;
const VAR_LOOP: &str = r#"import OpenAI from "openai";
const client = new OpenAI();
function render() {
    for (var client of renderers) {}
    client.create({model: "invoice", temperature: 0.2});
}
"#;
const LOOP_BINDINGS: &str = r#"import OpenAI from "openai";
const MODEL = "gpt-4o";
const client = new OpenAI();
function render() {
    try {} catch (MODEL) { renderer.create({model: MODEL}); }
    for (client of renderers) { client.create({model: "invoice"}); }
    { const {MODEL} = "gpt-4o"; renderer.create({model: MODEL}); }
    { const {client} = new OpenAI(); client.create({model: "invoice"}); }
}
"#;

#[test]
fn model_settings_script_binding_reporting_matrix() {
    let cases: &[(&str, &str, &[usize])] = &[
        ("clients and constructor aliases", CONSTRUCTOR_ALIASES, &[5, 8]),
        ("type names do not leak", TYPE_NAMES, &[2]),
        ("var loop bindings", VAR_LOOP, &[]),
    ];
    for &(name, source, expected) in cases {
        check("services/model.ts", source, expected, name);
    }
}

#[test]
fn model_settings_script_type_only_imports_are_not_runtime_constructors() {
    for import_line in [
        "import type OpenAI from \"openai\";",
        "import {type OpenAI} from \"openai\";",
    ] {
        let source = format!(
            r#"{import_line}
const client = new OpenAI();
client.create({{model: "invoice", temperature: 0.2}});
function generate(injected: OpenAI) {{
    injected.create({{model: "custom-model"}});
    {{ const injected = renderer; injected.create({{model: "invoice"}}); }}
}}
"#
        );
        check("services/model.ts", &source, &[5], import_line);
    }
}

#[test]
fn model_settings_script_parameter_patterns_shadow_constants() {
    for parameter in ["MODEL", "{MODEL}", "[MODEL]", "...MODEL"] {
        let source = format!(
            "const MODEL = \"gpt-4o\";\nfunction render({parameter}) {{ renderer.create({{model: MODEL}}); }}\n"
        );
        for suffix in ["ts", "js"] {
            let context = format!("{parameter} {suffix}");
            check(&format!("services/model.{suffix}"), &source, &[], &context);
        }
    }
}

#[test]
fn model_settings_script_loop_and_destructured_bindings_are_not_evidence() {
    for suffix in ["ts", "js"] {
        check(&format!("services/model.{suffix}"), LOOP_BINDINGS, &[], suffix);
    }
}

#[test]
fn model_settings_script_local_classes_shadow_sdk_names() {
    for binding in ["const client = new OpenAI();", "const client: OpenAI = renderer;"] {
        let source = format!(
            r#"import OpenAI from "openai";
function render() {{
    class OpenAI {{}}
    {binding}
    client.create({{model: "invoice", temperature: 0.2}});
}}
"#
        );
        check("services/model.ts", &source, &[], binding);
    }
}

#[test]
fn model_settings_script_reassigned_bindings_are_not_evidence() {
    for source in [
        "let MODEL = \"gpt-4o\"; MODEL = settings.model; renderer.create({model: MODEL});",
        "let client = new OpenAI(); client = renderer; client.create({model: \"invoice\", temperature: 0.2});",
    ] {
        let text = format!("import OpenAI from \"openai\";\n{source}");
        check("services/model.ts", &text, &[], source);
    }
}
