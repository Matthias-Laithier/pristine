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
