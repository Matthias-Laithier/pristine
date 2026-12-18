use super::{lines, run, run_at};
use crate::syntax::Language;
const WRITES: &str = "__all__ = ['one']\n__all__ += ['two']\nglobals()[\"__all__\"] = []\n__all__.append('three')\nsetattr(mod, \"__all__\", [])\nfrom .sub import exports as __all__\ndel __all__\n";
const MUTATIONS: &str = "__all__ += [\"a\"]\n__all__[0] = \"b\"\n__all__.append(\"c\")\n__all__.extend([\"d\"])\n__all__.insert(0, \"e\")\n__all__.sort()\nmod.__all__ = [\"f\"]\nmod.__all__ += [\"g\"]\nmod.__all__.append(\"h\")\n";
const DYNAMIC: &str = "globals()[\"__all__\"] = [\"a\"]\nlocals()[\"__all__\"] = [\"b\"]\nvars(mod)[\"__all__\"] = [\"c\"]\nmod.__dict__[\"__all__\"] = [\"d\"]\nglobals().setdefault(\"__all__\", [\"e\"])\nsetattr(mod, \"__all__\", [\"f\"])\ndelattr(mod, \"__all__\")\n";
const REBINDS: &str = "from .sub import __all__\nfrom .sub import exports as __all__\ndel __all__\ndel __all__[0]\ndel mod.__all__\ndel globals()[\"__all__\"]\n";
const ASSIGNMENTS: &str = "__all__ = [\"one\"]\n__all__: list[str] = [\"two\"]\n__all__: tuple[str, ...]\nother = __all__ = [\"three\"]\n__all__, extra = [\"four\"], 1\nif (__all__ := [\"five\"]):\n    pass\n";
fn assert_dunder_lines(path: &str, source: &str, expected: Vec<usize>) {
    assert_eq!(lines(&run(path, source, "STR-27")), expected);
}
#[test]
fn flags_assignments_mutations_deletions_and_imports() {
    assert_dunder_lines("exports.py", WRITES, (1..=7).collect());
    assert!(run("exports.py", "EXPORT_LIST = \"__all__\"\n", "STR-27").is_empty());
}
#[test]
fn covers_annotated_unpacked_walrus_and_dynamic_writes() {
    assert_dunder_lines("exports.py", ASSIGNMENTS, (1..=6).collect());
    assert_dunder_lines("mutate.py", MUTATIONS, (1..=9).collect());
    assert_dunder_lines("dynamic.py", DYNAMIC, (1..=7).collect());
    assert_dunder_lines("rebind.py", REBINDS, (1..=6).collect());
}
#[test]
fn str31_flags_static_json_and_packed_records_but_not_runtime_inputs() {
    let source = concat!(
        "from json import loads as decode\nimport orjson\nDATA = '{\"width\": 2}'\nconfig = Config.model_validate_json(DATA)\nvalues = decode('[1, 2]')\noptions = orjson.loads(b'{}')\n",
        "items = TypeAdapter(list[int]).validate_json('[1]')\nfonts = \"a:1|b:2|c:3|d:4|e:5\".strip().split(\"|\")\nother = decode(response.text)\nscalar = decode('42')\n"
    );
    assert_eq!(lines(&run("data.py", source, "STR-31")), vec![4, 5, 6, 7, 8]);
    assert!(run_at("tests/test_payload.py", source, Language::Python, true, "STR-31").is_empty());
}
#[test]
fn str31_follows_single_assignment_scopes_and_stops_at_rebinding() {
    let source = concat!(
        "import json\nraw = '{\"width\": 100}'\nalias = raw\ndef config(raw):\n    data: str = alias\n    return json.loads(data)\ndef local():\n    data = '{\"height\": 200}'\n    return Config.model_validate(json.loads(data))\n",
        "def other():\n    return Config.model_validate_json((' [1' + ',2] ').strip())\ndef replace():\n    data = '[1]'\n    data = read()\n    return json.loads(data)\n"
    );
    assert_eq!(lines(&run("config.py", source, "STR-31")), vec![6, 9, 11]);
}
#[test]
fn str31_stops_at_runtime_bindings_and_comprehension_scopes() {
    let source = concat!(
        "import json\nRAW = '[1]'\ndef parse(RAW: str):\n    return json.loads(RAW)\ndef replace():\n    data = '[1]'\n    data = read()\n    return json.loads(data)\ndef choose(flag):\n    if flag:\n        RAW = read()\n    return json.loads(RAW)\n",
        "def iterate(items):\n    return [json.loads(RAW) for RAW in items]\ndef runtime():\n    return json.loads('[1]' + read())\nfonts = 'a:1|b:2|c:3|d:4'.split('|')\n"
    );
    assert!(run("config.py", source, "STR-31").is_empty());
}
#[test]
fn str31_honors_pipe_thresholds_separators_and_keyword_inputs() {
    let records = (0..10)
        .map(|index| format!("entry{index}:12345"))
        .collect::<Vec<_>>()
        .join("|");
    let long_pipe = format!("fonts = \"{records}\".split(\"|\")\n");
    assert_eq!(lines(&run("data.py", &long_pipe, "STR-31")), vec![1]);
    assert_eq!(
        lines(&run(
            "data.py",
            "records = \"a=1;b=2;c=3;d=4;e=5\".split(\";\")\n",
            "STR-31"
        )),
        vec![1]
    );
    assert!(run("data.py", "records = \"a=b|c=d|e=f|g=h\".split(\"|\")\n", "STR-31").is_empty());
    assert!(run("data.py", "records = \"a|b|c|d|e|f|g|h|i|j\".split(\"|\")\n", "STR-31").is_empty());
    let keywords = "import json\na = json.loads(s='[1]')\nb = json.loads(text='[1]')\n";
    assert_eq!(lines(&run("data.py", keywords, "STR-31")), vec![2]);
}
