from pristine.checks.boundaries.backend.pydantic_perf.check import CHECK
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import parse_file

CHECK_ID = "SAFE-33"
SETTINGS_SOURCE = """import typing
from typing import Optional
from pydantic import Secret, SecretStr
from pydantic_settings import BaseSettings

class AppSettings(BaseSettings):
    password: str
    db_passwd: str = ""
    openai_api_key: str | None = None
    auth_token: Optional[str] = None
    STRIPE_WEBHOOK_SECRET: typing.Optional[str] = None
    signing_secret: None | str = None
    safe_secret: SecretStr
    safe_token: Secret[str]
    optional_key: SecretStr | None = None
    api_key_header: str = "X-API-Key"
    password_min_length: int = 12

class PlainConfig:
    password: str = "ignored"
"""


def _scan(path: str, source: str) -> list[Finding]:
    return CHECK.run(parse_file(path, source, "python"))


def test_flags_function_scoped_type_adapter_and_exempts_module_and_param() -> None:
    source = (
        "import pydantic\n"
        "from pydantic import TypeAdapter\n"
        "USERS = TypeAdapter(list[str])\n"
        "def bad_parse(raw: bytes) -> list[int]:\n"
        "    return TypeAdapter(list[int]).validate_json(raw)\n"
        "def bad_qualified(raw: bytes) -> dict[str, int]:\n"
        "    return pydantic.TypeAdapter(dict[str, int]).validate_json(raw)\n"
        "def dynamic_builder(model_type: type, raw: bytes) -> object:\n"
        "    return TypeAdapter(model_type).validate_json(raw)\n"
        "def dynamic_kw(schema: type, raw: bytes) -> object:\n"
        "    return TypeAdapter(type=schema).validate_json(raw)\n"
    )
    findings = _scan("src/parsers.py", source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (5, CHECK_ID, Severity.WARNING),
        (7, CHECK_ID, Severity.WARNING),
    ]
    assert "recompiles its Rust schema" in findings[0].message


def test_flags_double_serde_round_trips_and_allows_direct_json_methods() -> None:
    source = (
        "import json\n"
        "import orjson\n"
        "from json import dumps as jdumps, loads as jloads\n"
        "def encode_bad(user: object) -> tuple[str, bytes, str]:\n"
        "    a = json.dumps(user.model_dump())\n"
        "    b = orjson.dumps(user.model_dump(mode='json'))\n"
        "    c = jdumps(user.model_dump())\n"
        "    return a, b, c\n"
        "def decode_bad(User: object, raw: bytes) -> tuple[object, object, object]:\n"
        "    a = User.model_validate(json.loads(raw))\n"
        "    b = User.model_validate(orjson.loads(raw))\n"
        "    c = User.model_validate(jloads(raw))\n"
        "    return a, b, c\n"
        "def good(User: object, user: object, raw: bytes, data: dict) -> tuple[str, object, str, object]:\n"
        "    return user.model_dump_json(), User.model_validate_json(raw), json.dumps(data), User.model_validate(data)\n"
    )
    findings = _scan("src/serde.py", source)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (5, CHECK_ID, Severity.WARNING),
        (7, CHECK_ID, Severity.WARNING),
        (10, CHECK_ID, Severity.WARNING),
        (11, CHECK_ID, Severity.WARNING),
        (12, CHECK_ID, Severity.WARNING),
    ]
    assert ".model_dump_json()" in findings[0].message
    assert ".model_validate_json()" in findings[2].message


def test_flags_plain_str_secret_fields_on_base_settings() -> None:
    findings = _scan("src/settings.py", SETTINGS_SOURCE)
    assert [(f.line, f.check_id, f.severity) for f in findings] == [
        (7, CHECK_ID, Severity.ERROR),
        (8, CHECK_ID, Severity.ERROR),
        (9, CHECK_ID, Severity.ERROR),
        (10, CHECK_ID, Severity.ERROR),
        (11, CHECK_ID, Severity.ERROR),
        (12, CHECK_ID, Severity.ERROR),
    ]
    assert (
        findings[0].message
        == "secret field 'password' on BaseSettings should use 'pydantic.SecretStr' instead of plain 'str'"
    )
    assert "STRIPE_WEBHOOK_SECRET" in findings[4].message


def test_test_paths_are_exempt() -> None:
    source = (
        "from pydantic import TypeAdapter\n"
        "from pydantic_settings import BaseSettings\n"
        "class S(BaseSettings):\n"
        "    api_key: str = 'test'\n"
        "def f() -> object:\n"
        "    return TypeAdapter(list[int])\n"
    )
    assert _scan("tests/test_settings.py", source) == []


def test_pydantic_perf_exempts_json_kwargs_param_generic_default_arg_cached_factory_and_flags_annotated_secret() -> (
    None
):
    source = (
        "import json\n"
        "import typing\n"
        "from functools import lru_cache\n"
        "from typing import Annotated\n"
        "from pydantic import Field, TypeAdapter\n"
        "from pydantic_settings import BaseSettings\n"
        "def pretty(user: object) -> tuple[str, str]:\n"
        "    return json.dumps(user.model_dump(), sort_keys=True), json.dumps(user.model_dump(), indent=2)\n"
        "def dynamic_list(model: type, raw: bytes) -> object:\n"
        "    return TypeAdapter(list[model]).validate_json(raw)\n"
        "def with_default(raw: bytes, adapter: object = TypeAdapter(list[int])) -> object:\n"
        "    return adapter.validate_json(raw)\n"
        "@lru_cache\n"
        "def get_adapter() -> TypeAdapter:\n"
        "    return TypeAdapter(list[int])\n"
        "class AppSettings(BaseSettings):\n"
        "    api_key: Annotated[str, Field(min_length=1)]\n"
        "    signing_secret: typing.Annotated[str | None, Field()] = None\n"
    )
    findings = _scan("src/perf_edges.py", source)
    assert [(f.line, f.severity) for f in findings] == [(17, Severity.ERROR), (18, Severity.ERROR)]
