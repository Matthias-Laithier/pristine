from tests.conftest import RunPristine, rule_findings


def test_flags_pydantic_v1_decorators_config_and_methods(run_pristine: RunPristine) -> None:
    source = (
        "from pydantic import BaseModel, ConfigDict, field_validator, validator\n"
        "class Legacy(BaseModel):\n"
        "    name: str\n"
        "    class Config:\n"
        "        frozen = True\n"
        "    @validator('name')\n"
        "    def check_name(cls, value: str) -> str:\n"
        "        return value\n"
        "class Modern(BaseModel):\n"
        "    model_config = ConfigDict(frozen=True)\n"
        "    name: str\n"
        "    @field_validator('name')\n"
        "    @classmethod\n"
        "    def check_name(cls, value: str) -> str:\n"
        "        return value\n"
        "def load(raw: dict[str, object]) -> Legacy:\n"
        "    return Legacy.parse_obj(raw)\n"
    )
    exit_code, report = run_pristine({"models.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-24") == [(4, "error"), (6, "error"), (17, "error")]


def test_flags_pydantic_v1_methods_without_local_pydantic_import_and_v1_shim(run_pristine: RunPristine) -> None:
    source = (
        "from pydantic.v1 import BaseModel\n"
        "from app.schemas import User\n"
        "def load(raw: dict[str, object]) -> User:\n"
        "    return User.parse_obj(raw)\n"
    )
    exit_code, report = run_pristine({"service.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-24") == [(1, "error"), (4, "error")]


def test_ignores_parse_file_when_pydantic_is_not_imported(run_pristine: RunPristine) -> None:
    source = "def load(parser, path: str) -> object:\n    return parser.parse_file(path)\n"
    exit_code, report = run_pristine({"parser.py": source})
    assert exit_code == 0
    assert rule_findings(report, "SAFE-24") == []


def test_flags_receiver_proven_v1_methods_and_ignores_http_and_dict(run_pristine: RunPristine) -> None:
    source = (
        "from pydantic import BaseModel\n"
        "class User(BaseModel):\n"
        "    name: str\n"
        "    def dump(self) -> dict[str, object]:\n"
        "        return self.dict()\n"
        "    def serialize(self) -> str:\n"
        "        return self.json()\n"
        "def process(user: User, response, raw: dict[str, int]) -> object:\n"
        "    cloned = user.copy()\n"
        "    created = User(name='a')\n"
        "    raw_json = response.json()\n"
        "    raw_copy = raw.copy()\n"
        "    return (User.schema(), User.schema_json(), created.dict(), cloned, raw_json, raw_copy)\n"
    )
    exit_code, report = run_pristine({"models.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-24") == [
        (5, "error"),
        (7, "error"),
        (9, "error"),
        (13, "error"),
        (13, "error"),
        (13, "error"),
    ]


def test_flags_configdict_json_encoders_and_contradictory_field_default_none(run_pristine: RunPristine) -> None:
    source = (
        "from typing import Optional\n"
        "from pydantic import BaseModel, ConfigDict, Field\n"
        "class Item(BaseModel):\n"
        "    model_config = ConfigDict(json_encoders={int: str})\n"
        "    count: int = Field(default=None, ge=0)\n"
        "    label: str = Field(default=None)\n"
        "    ok_union: int | None = Field(default=None, ge=0)\n"
        "    ok_opt: Optional[str] = Field(default=None, min_length=1)\n"
        "    ok_val: int = Field(default=0, ge=0)\n"
    )
    exit_code, report = run_pristine({"items.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-24") == [(4, "warning"), (5, "error"), (6, "error")]


def test_flags_model_construct_in_non_test_code(run_pristine: RunPristine) -> None:
    source = (
        "from pydantic import BaseModel\n"
        "class User(BaseModel):\n"
        "    name: str\n"
        "def build(payload: dict[str, object]) -> User:\n"
        "    return User.model_construct(**payload)\n"
    )
    exit_code, report = run_pristine({"service.py": source})
    assert exit_code == 0
    assert rule_findings(report, "SAFE-24") == [(5, "warning")]


def test_allows_model_construct_in_tests(run_pristine: RunPristine) -> None:
    source = (
        "from pydantic import BaseModel\n"
        "class User(BaseModel):\n"
        "    name: str\n"
        "def test_build() -> None:\n"
        "    assert User.model_construct(name='a').name == 'a'\n"
    )
    _, report = run_pristine({"tests/test_service.py": source})
    assert rule_findings(report, "SAFE-24") == []


def test_recognizes_complex_generic_optional_annotations_for_field_default_none(run_pristine: RunPristine) -> None:
    source = (
        "from typing import Annotated, Optional, Union\n"
        "from pydantic import BaseModel, Field\n"
        "class Payload(BaseModel):\n"
        "    job_owners: list[str] | None = Field(default=None, max_length=100)\n"
        "    sections: list[dict[str, str]] | None = Field(default=None, description='sections')\n"
        "    reversed_union: None | list[str] = Field(default=None)\n"
        "    legacy_union: Union[list[str], None] = Field(default=None)\n"
        "    legacy_opt: Optional[list[dict[str, str]]] = Field(default=None)\n"
        "    annotated_opt: Annotated[list[str] | None, 'meta'] = Field(default=None)\n"
        "    required_list: list[str] = Field(default=None)\n"
    )
    exit_code, report = run_pristine({"payload.py": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-24") == [(10, "error")]
