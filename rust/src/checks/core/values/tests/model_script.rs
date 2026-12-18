use super::parsing::expect_model as check;

const SCRIPT_SETTINGS: &str = r#"import OpenAI from "openai";
const MODEL = "custom-model";
const client = new OpenAI();
async function generate(settings) {
    await client.chat.completions.create({model: MODEL, temperature: 0.2, top_p: 0.8});
    await client.chat.completions.create({model: settings.model, temperature: 0, top_p: 1});
}
"#;
const UNKNOWN_CALLS: &str = r#"async function generate(settings) {
    await renderer.create({model: "invoice", temperature: 0.2});
    await provider.create({model: "gpt-4o", temperature: 0.2});
    await provider.create({model: settings.model, temperature: settings.temperature});
}
"#;
const SHORTHAND_MODEL: &str = r#"const model = "gpt-4o";
async function generate() {
    await provider.create({model});
}
"#;
const TYPED_CLIENT: &str = r#"import {OpenAI as ModelClient} from "openai";
async function generate(client: ModelClient) {
    await client.responses.create({model: "custom-model"});
}
"#;
const UNRELATED_NAMES: &str = r#"import OpenAI from "openai";
const MODEL = "gpt-4o";
function setup() { const client = new OpenAI(); }
function render(client, MODEL) {
    client.create({model: "invoice", temperature: 0.2});
    renderer.create({model: MODEL});
}
"#;
const TYPE_ONLY_CLIENT: &str = r#"import type OpenAI from "openai";
function generate(client: OpenAI) {
    return client.responses.create({model: "custom-model", temperature: 0.2});
}
"#;
const BLOCK_CONSTANTS: &str = r#"const MODEL = "gpt-4o";
function generate() {
    { const MODEL = "invoice"; renderer.create({model: MODEL}); }
    provider.create({model: MODEL});
    { const MODEL = "claude-sonnet"; provider.create({model: MODEL}); }
    { let MODEL; renderer.create({model: MODEL}); }
}
"#;
const COMPUTED_MODEL: &str = r#"import OpenAI from "openai";
const client = new OpenAI();
async function generate(settings) {
    await client.responses.create({model: `model-${settings.version}`, temperature: settings.temperature});
}
"#;
const SIBLING_CONSTANTS: &str = r#"const MODEL = "gpt-4o";
function unrelated() { const MODEL = "invoice"; }
function generate() { provider.create({model: MODEL}); }
"#;

#[test]
fn model_settings_reports_script_settings() {
    for suffix in ["ts", "tsx", "js"] {
        check(&format!("services/model.{suffix}"), SCRIPT_SETTINGS, &[5, 5, 5], suffix);
    }
}

#[test]
fn model_settings_script_reporting_matrix() {
    let cases: &[(&str, &str, &[usize])] = &[
        ("unknown calls", UNKNOWN_CALLS, &[3, 3]),
        ("shorthand constants", SHORTHAND_MODEL, &[3]),
        ("typed SDK parameters", TYPED_CLIENT, &[3]),
        ("unrelated names", UNRELATED_NAMES, &[]),
        ("type-only injection", TYPE_ONLY_CLIENT, &[3, 3]),
        ("block constant scopes", BLOCK_CONSTANTS, &[4, 5]),
    ];
    for &(name, source, expected) in cases {
        check("services/model.ts", source, expected, name);
    }
}

#[test]
fn model_settings_script_computed_models_are_exempt() {
    check("services/model.ts", COMPUTED_MODEL, &[], "computed model");
    let literal = COMPUTED_MODEL.replace("`model-${settings.version}`", "\"gpt-4o\"");
    check("tests/model.test.ts", &literal, &[], "test module");
}

#[test]
fn model_settings_script_sibling_constants_do_not_replace_module_bindings() {
    for suffix in ["ts", "js"] {
        check(&format!("services/model.{suffix}"), SIBLING_CONSTANTS, &[3], suffix);
    }
}
