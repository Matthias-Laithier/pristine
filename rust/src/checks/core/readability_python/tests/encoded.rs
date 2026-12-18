use super::parsing::{lines, run, run_at};
use crate::syntax::Language;

#[test]
fn str31_flags_static_json_and_packed_records_but_not_runtime_inputs() {
    let source = concat!(
        "from json import loads as decode\n",
        "import orjson\n",
        "DATA = '{\"width\": 2}'\n",
        "config = Config.model_validate_json(DATA)\n",
        "values = decode('[1, 2]')\n",
        "options = orjson.loads(b'{}')\n",
        "items = TypeAdapter(list[int]).validate_json('[1]')\n",
        "fonts = \"a:1|b:2|c:3|d:4|e:5\".strip().split(\"|\")\n",
        "other = decode(response.text)\n",
        "scalar = decode('42')\n",
    );
    assert_eq!(lines(&run("data.py", source, "STR-31")), vec![4, 5, 6, 7, 8]);
    assert!(run_at("tests/test_payload.py", source, Language::Python, true, "STR-31").is_empty());
}
#[test]
fn str31_follows_single_assignment_scopes_and_stops_at_rebinding() {
    let source = concat!(
        "import json\n",
        "raw = '{\"width\": 100}'\n",
        "alias = raw\n",
        "def config(raw):\n",
        "    data: str = alias\n",
        "    return json.loads(data)\n",
        "def local():\n",
        "    data = '{\"height\": 200}'\n",
        "    return Config.model_validate(json.loads(data))\n",
        "def other():\n",
        "    return Config.model_validate_json((' [1' + ',2] ').strip())\n",
        "def replace():\n",
        "    data = '[1]'\n",
        "    data = read()\n",
        "    return json.loads(data)\n",
    );
    assert_eq!(lines(&run("config.py", source, "STR-31")), vec![6, 9, 11]);
}
#[test]
fn str31_stops_at_runtime_bindings_and_comprehension_scopes() {
    let source = concat!(
        "import json\n",
        "RAW = '[1]'\n",
        "def parse(RAW: str):\n",
        "    return json.loads(RAW)\n",
        "def replace():\n",
        "    data = '[1]'\n",
        "    data = read()\n",
        "    return json.loads(data)\n",
        "def choose(flag):\n",
        "    if flag:\n",
        "        RAW = read()\n",
        "    return json.loads(RAW)\n",
        "def iterate(items):\n",
        "    return [json.loads(RAW) for RAW in items]\n",
        "def runtime():\n",
        "    return json.loads('[1]' + read())\n",
        "fonts = 'a:1|b:2|c:3|d:4'.split('|')\n",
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
