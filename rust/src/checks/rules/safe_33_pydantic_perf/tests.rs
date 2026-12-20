use crate::checks::boundaries::backend::test_support::{Severity, lines, lines_and_severities, py, py_at, run_at};
use crate::checks::rules::safe_33_pydantic_perf::perf::check_pydantic_perf as run;
use crate::syntax::Language;

const TYPE_ADAPTER_CALLS: &str = r#"import pydantic
from pydantic import TypeAdapter
USERS = TypeAdapter(list[str])
def bad_parse(raw: bytes) -> list[int]:
    return TypeAdapter(list[int]).validate_json(raw)
def bad_qualified(raw: bytes) -> dict[str, int]:
    return pydantic.TypeAdapter(dict[str, int]).validate_json(raw)
def dynamic_builder(model_type: type, raw: bytes) -> object:
    return TypeAdapter(model_type).validate_json(raw)
def dynamic_kw(schema: type, raw: bytes) -> object:
    return TypeAdapter(type=schema).validate_json(raw)
"#;

const DOUBLE_SERDE: &str = r#"import json
import orjson
from json import dumps as jdumps, loads as jloads
def encode_bad(user: object) -> tuple[str, bytes, str]:
    a = json.dumps(user.model_dump())
    b = orjson.dumps(user.model_dump(mode='json'))
    c = jdumps(user.model_dump())
    return a, b, c
def decode_bad(User: object, raw: bytes) -> tuple[object, object, object]:
    a = User.model_validate(json.loads(raw))
    b = User.model_validate(orjson.loads(raw))
    c = User.model_validate(jloads(raw))
    return a, b, c
def good(User: object, user: object, raw: bytes, data: dict) -> tuple[str, object, str, object]:
    return user.model_dump_json(), User.model_validate_json(raw), json.dumps(data), User.model_validate(data)
"#;

const PRETTY_JSON: &str = "import json\ndef pretty(user):\n    return json.dumps(user.model_dump(), sort_keys=True)\n";

const SECRET_FIELDS: &str = r#"import typing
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
"#;

const ANNOTATED_SECRETS: &str = r#"import json
import typing
from functools import lru_cache
from typing import Annotated
from pydantic import Field, TypeAdapter
from pydantic_settings import BaseSettings
def pretty(user: object) -> tuple[str, str]:
    return json.dumps(user.model_dump(), sort_keys=True), json.dumps(user.model_dump(), indent=2)
def dynamic_list(model: type, raw: bytes) -> object:
    return TypeAdapter(list[model]).validate_json(raw)
def with_default(raw: bytes, adapter: object = TypeAdapter(list[int])) -> object:
    return adapter.validate_json(raw)
@lru_cache
def get_adapter() -> TypeAdapter:
    return TypeAdapter(list[int])
class AppSettings(BaseSettings):
    api_key: Annotated[str, Field(min_length=1)]
    signing_secret: typing.Annotated[str | None, Field()] = None
"#;

const DYNAMIC_DEFAULT: &str = r#"from datetime import datetime
from pydantic import Field
class Model:
    created_at: datetime = Field(default=datetime.now())
"#;

#[test]
fn safe_33_type_adapter_is_hoisted_or_parameter_exempt() {
    let findings = run_at(run, "src/parsers.py", TYPE_ADAPTER_CALLS, Language::Python);
    assert_eq!(
        lines_and_severities(&findings),
        [(5, Severity::Warning), (7, Severity::Warning)]
    );
    assert!(findings[0].message.contains("recompiles its Rust schema"));
}
#[test]
fn safe_33_flags_double_serde_but_not_extra_json_options() {
    let findings = run_at(run, "src/serde.py", DOUBLE_SERDE, Language::Python);
    assert_eq!(lines(&findings), [5, 7, 10, 11, 12]);
    assert!(findings[0].message.contains(".model_dump_json()"));
    assert!(findings[2].message.contains(".model_validate_json()"));
    assert!(py(run, PRETTY_JSON).is_empty());
}
#[test]
fn safe_33_plain_str_secret_fields_on_base_settings() {
    let findings = run_at(run, "src/settings.py", SECRET_FIELDS, Language::Python);
    assert_eq!(lines(&findings), [7, 8, 9, 10, 11, 12]);
    assert_eq!(
        findings[0].message,
        "secret field 'password' on BaseSettings should use 'pydantic.SecretStr' instead of plain 'str'"
    );
    assert!(findings[4].message.contains("STRIPE_WEBHOOK_SECRET"));
}
#[test]
fn safe_33_annotated_secrets_and_adapter_exemptions() {
    let findings = run_at(run, "src/perf_edges.py", ANNOTATED_SECRETS, Language::Python);
    assert_eq!(
        lines_and_severities(&findings),
        [(17, Severity::Error), (18, Severity::Error)]
    );
    assert!(py_at(run, "tests/test_settings.py", ANNOTATED_SECRETS).is_empty());
    let dynamic = py(run, DYNAMIC_DEFAULT);
    assert_eq!(lines_and_severities(&dynamic), [(4, Severity::Error)]);
    assert_eq!(
        dynamic[0].message,
        "Field(default=datetime.now()) evaluates once at class definition/import time instead of per instance; use default_factory="
    );
}
