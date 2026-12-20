use super::CHECK;
use crate::checks::core::test_support::{finding_lines, run_check_at, run_python_check};
use crate::reports::findings::Severity;
use crate::syntax::Language;

const RUST: Language = Language::Rust;
const ENCODED_BAD: &str = concat!(
    "use serde_json::from_str;\n",
    "const RAW: &str = \"[1, 2]\";\n",
    "const TABLE: &str = \"free|USD|0\\npro|USD|29\\nteam|USD|99\\nscale|USD|299\\nenterprise|USD|999\";\n",
    "const PLANS: &[&str] = &[\"free|USD|0\", \"pro|USD|29\", \"team|USD|99\", \"scale|USD|299\", \"enterprise|USD|999\"];\n",
    "fn load() {\n",
    "    let _a = serde_json::from_str::<Config>(r#\"{\"width\": 2}\"#);\n",
    "    let _b = serde_json::from_slice::<Vec<u8>>(RAW.as_bytes());\n",
    "    let _c = from_str::<Config>(concat!(\"{\", \"\\\"a\\\": 1\", \"}\"));\n",
    "    let _d: Vec<_> = \"a:1|b:2|c:3|d:4|e:5\".trim().split('|').collect();\n",
    "    let _e: Vec<_> = TABLE.lines().collect();\n",
    "    let _f = vec![\"us:USD:100\", \"eu:EUR:200\", \"uk:GBP:150\", \"jp:JPY:300\", \"ca:CAD:120\"];\n",
    "}\n",
);
const ENCODED_SCOPING_GOOD: &str = concat!(
    "const RAW: &str = r#\"{\"a\": 1}\"#;\n",
    "#[cfg(test)]\nconst TEST_ONLY: &str = r#\"{\"t\": 1}\"#;\n",
    "#[cfg(unix)]\nconst CFG: &str = r#\"{\"os\": 1}\"#;\n",
    "#[cfg(windows)]\nconst CFG: &str = r#\"{\"os\": 2}\"#;\n",
    "fn producer() { let data = r#\"{\"x\": 1}\"#; let _ = data; }\n",
    "fn consumer(data: &str, opt: Option<&str>, items: &[&str]) {\n",
    "    let _ = serde_json::from_str::<Config>(data);\n",
    "    let _ = serde_json::from_str::<Config>(TEST_ONLY);\n",
    "    let _ = serde_json::from_str::<Config>(CFG);\n",
    "    let _ = |RAW: &str| serde_json::from_str::<Config>(RAW);\n",
    "    match opt { Some(RAW) => { let _ = serde_json::from_str::<Config>(RAW); } None => {} }\n",
    "    if let Some(RAW) = opt { let _ = serde_json::from_str::<Config>(RAW); }\n",
    "    for RAW in items { let _ = serde_json::from_str::<Config>(RAW); }\n",
    "}\n",
    "fn shadowed_param(RAW: &str) { let _ = serde_json::from_str::<Config>(RAW); }\n",
    "mod inner {\n",
    "    use crate::runtime::RAW;\n",
    "    fn load() { let _ = serde_json::from_str::<Config>(RAW); }\n",
    "}\n",
    "struct Holder;\n",
    "impl Holder {\n",
    "    const ASSOC: &str = r#\"{\"a\": 1}\"#;\n",
    "    fn load() { let _ = serde_json::from_str::<Config>(ASSOC); }\n",
    "}\n",
);
const ENCODED_PATTERNS_GOOD: &str = concat!(
    "const TUPLES: &[(&str, &str, usize, &str)] = &[\n",
    "    (\"fetch\", \"signal\", 1, \"fix\"), (\"get\", \"timeout\", 1, \"fix\"),\n",
    "    (\"post\", \"timeout\", 2, \"fix\"), (\"put\", \"timeout\", 2, \"fix\"), (\"delete\", \"timeout\", 1, \"fix\"),\n",
    "];\n",
    "const OAUTH: &[&str] = &[\"users:profile:read\", \"orders:items:write\", \"billing:plan:admin\", \"audit:logs:read\", \"team:roles:write\"];\n",
    "const SCOPES: &[&str] = &[\"oauth:token:read\", \"oauth:token:write\", \"oauth:user:read\", \"oauth:user:write\", \"oauth:admin:all\"];\n",
    "const URNS: &[&str] = &[\"urn:ietf:params:oauth:1\", \"urn:ietf:params:oauth:2\", \"urn:ietf:params:oauth:3\", \"urn:ietf:params:oauth:4\", \"urn:ietf:params:oauth:5\"];\n",
    "const ALT: &[&str] = &[\"foo|bar\", \"baz|qux\", \"cat|dog\", \"one|two\", \"red|blue\"];\n",
    "const REGEX: &[&str] = &[\"a|b|c*\", \"d|e|f+\", \"g|h|i?\", \"j|k|^l\", \"m|n|o$\"];\n",
    "const LINTS: &[&str] = &[\"clippy::all\", \"clippy::pedantic\", \"clippy::nursery\", \"clippy::cargo\", \"clippy::style\"];\n",
    "const TIMES: &[&str] = &[\"10:00:00\", \"11:00:00\", \"12:00:00\", \"13:00:00\", \"14:00:00\"];\n",
);

#[test]
fn str31_flags_static_json_and_packed_records_but_not_runtime_inputs() {
    let source = concat!(
        "from json import loads as decode\nimport orjson\nDATA = '{\"width\": 2}'\nconfig = Config.model_validate_json(DATA)\nvalues = decode('[1, 2]')\noptions = orjson.loads(b'{}')\n",
        "items = TypeAdapter(list[int]).validate_json('[1]')\nfonts = \"a:1|b:2|c:3|d:4|e:5\".strip().split(\"|\")\nother = decode(response.text)\nscalar = decode('42')\n"
    );
    assert_eq!(
        finding_lines(&run_python_check(&CHECK, "data.py", source)),
        vec![4, 5, 6, 7, 8]
    );
    assert!(run_check_at(&CHECK, "tests/test_payload.py", source, Language::Python, true).is_empty());
}

#[test]
fn str31_follows_single_assignment_scopes_and_stops_at_rebinding() {
    let source = concat!(
        "import json\nraw = '{\"width\": 100}'\nalias = raw\ndef config(raw):\n    data: str = alias\n    return json.loads(data)\ndef local():\n    data = '{\"height\": 200}'\n    return Config.model_validate(json.loads(data))\n",
        "def other():\n    return Config.model_validate_json((' [1' + ',2] ').strip())\ndef replace():\n    data = '[1]'\n    data = read()\n    return json.loads(data)\n"
    );
    assert_eq!(
        finding_lines(&run_python_check(&CHECK, "config.py", source)),
        vec![6, 9, 11]
    );
}

#[test]
fn str31_stops_at_runtime_bindings_and_comprehension_scopes() {
    let source = concat!(
        "import json\nRAW = '[1]'\ndef parse(RAW: str):\n    return json.loads(RAW)\ndef replace():\n    data = '[1]'\n    data = read()\n    return json.loads(data)\ndef choose(flag):\n    if flag:\n        RAW = read()\n    return json.loads(RAW)\n",
        "def iterate(items):\n    return [json.loads(RAW) for RAW in items]\ndef runtime():\n    return json.loads('[1]' + read())\nfonts = 'a:1|b:2|c:3|d:4'.split('|')\n"
    );
    assert!(run_python_check(&CHECK, "config.py", source).is_empty());
}

#[test]
fn str31_honors_pipe_thresholds_separators_and_keyword_inputs() {
    let records = (0..10)
        .map(|index| format!("entry{index}:12345"))
        .collect::<Vec<_>>()
        .join("|");
    let long_pipe = format!("fonts = \"{records}\".split(\"|\")\n");
    assert_eq!(finding_lines(&run_python_check(&CHECK, "data.py", &long_pipe)), vec![1]);
    assert_eq!(
        finding_lines(&run_python_check(
            &CHECK,
            "data.py",
            "records = \"a=1;b=2;c=3;d=4;e=5\".split(\";\")\n",
        )),
        vec![1]
    );
    assert!(run_python_check(&CHECK, "data.py", "records = \"a=b|c=d|e=f|g=h\".split(\"|\")\n").is_empty());
    assert!(run_python_check(&CHECK, "data.py", "records = \"a|b|c|d|e|f|g|h|i|j\".split(\"|\")\n").is_empty());
    let keywords = "import json\na = json.loads(s='[1]')\nb = json.loads(text='[1]')\n";
    assert_eq!(finding_lines(&run_python_check(&CHECK, "data.py", keywords)), vec![2]);
}

#[test]
fn str31_flags_high_confidence_rust_encoded_data_and_protects_scopes_and_patterns() {
    let findings = run_check_at(&CHECK, "src/plans.rs", ENCODED_BAD, RUST, false);
    assert_eq!(finding_lines(&findings), vec![4, 6, 7, 8, 9, 10, 11]);
    assert!(findings.iter().all(|item| item.severity == Severity::Error));
    assert!(run_check_at(&CHECK, "src/plans.rs", ENCODED_SCOPING_GOOD, RUST, false).is_empty());
    assert!(run_check_at(&CHECK, "src/plans.rs", ENCODED_PATTERNS_GOOD, RUST, false).is_empty());
    assert!(run_check_at(&CHECK, "tests/plans.rs", ENCODED_BAD, RUST, true).is_empty());
}
