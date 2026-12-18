use super::check_pydantic_v1;
use crate::checks::boundaries::data_flow::common::test_support::parse;
use crate::reports::findings::Severity;
use crate::syntax::{Language, ParsedFile};

fn found(parsed: &ParsedFile) -> Vec<(usize, Severity)> {
    check_pydantic_v1(parsed)
        .into_iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}

#[test]
fn flags_decorators_config_and_methods() {
    let source = "from pydantic import BaseModel, ConfigDict, field_validator, validator\n\
                  class Legacy(BaseModel):\n\
                  \x20   name: str\n\
                  \x20   class Config:\n\
                  \x20       frozen = True\n\
                  \x20   @validator('name')\n\
                  \x20   def check_name(cls, value: str) -> str:\n\
                  \x20       return value\n\
                  class Modern(BaseModel):\n\
                  \x20   model_config = ConfigDict(frozen=True)\n\
                  \x20   name: str\n\
                  \x20   @field_validator('name')\n\
                  \x20   @classmethod\n\
                  \x20   def check_name(cls, value: str) -> str:\n\
                  \x20       return value\n\
                  def load(raw: dict[str, object]) -> Legacy:\n\
                  \x20   return Legacy.parse_obj(raw)\n";
    assert_eq!(
        found(&parse("models.py", source)),
        vec![(4, Severity::Error), (6, Severity::Error), (17, Severity::Error)]
    );
}

#[test]
fn flags_v1_shim_without_local_import() {
    let source = "from pydantic.v1 import BaseModel\n\
                  from app.schemas import User\n\
                  def load(raw: dict[str, object]) -> User:\n\
                  \x20   return User.parse_obj(raw)\n";
    assert_eq!(
        found(&parse("service.py", source)),
        vec![(1, Severity::Error), (4, Severity::Error)]
    );
}

#[test]
fn receiver_proven_methods_ignore_http_and_dict() {
    let source = "from pydantic import BaseModel\n\
                  class User(BaseModel):\n\
                  \x20   name: str\n\
                  \x20   def dump(self) -> dict[str, object]:\n\
                  \x20       return self.dict()\n\
                  \x20   def serialize(self) -> str:\n\
                  \x20       return self.json()\n\
                  def process(user: User, response, raw: dict[str, int]) -> object:\n\
                  \x20   cloned = user.copy()\n\
                  \x20   created = User(name='a')\n\
                  \x20   raw_json = response.json()\n\
                  \x20   raw_copy = raw.copy()\n\
                  \x20   return (User.schema(), User.schema_json(), created.dict(), cloned, raw_json, raw_copy)\n";
    assert_eq!(
        found(&parse("models.py", source)),
        vec![
            (5, Severity::Error),
            (7, Severity::Error),
            (9, Severity::Error),
            (13, Severity::Error),
            (13, Severity::Error),
            (13, Severity::Error),
        ]
    );
}

#[test]
fn flags_json_encoders_and_field_default_none() {
    let source = "from typing import Optional\n\
                  from pydantic import BaseModel, ConfigDict, Field\n\
                  class Item(BaseModel):\n\
                  \x20   model_config = ConfigDict(json_encoders={int: str})\n\
                  \x20   count: int = Field(default=None, ge=0)\n\
                  \x20   label: str = Field(default=None)\n\
                  \x20   ok_union: int | None = Field(default=None, ge=0)\n\
                  \x20   ok_opt: Optional[str] = Field(default=None, min_length=1)\n\
                  \x20   ok_val: int = Field(default=0, ge=0)\n";
    assert_eq!(
        found(&parse("items.py", source)),
        vec![(4, Severity::Warning), (5, Severity::Error), (6, Severity::Error)]
    );
}

#[test]
fn flags_model_construct_outside_tests() {
    let source = "from pydantic import BaseModel\n\
                  class User(BaseModel):\n\
                  \x20   name: str\n\
                  def build(payload: dict[str, object]) -> User:\n\
                  \x20   return User.model_construct(**payload)\n";
    assert_eq!(found(&parse("service.py", source)), vec![(5, Severity::Warning)]);
    let test = ParsedFile::parse(
        "tests/test_service.py".to_string(),
        Language::Python,
        source.to_string(),
        true,
    )
    .expect("parse");
    assert!(check_pydantic_v1(&test).is_empty());
}

#[test]
fn ignores_parse_file_without_pydantic_import() {
    let parsed = parse(
        "parser.py",
        "def load(parser, path: str) -> object:\n    return parser.parse_file(path)\n",
    );
    assert!(check_pydantic_v1(&parsed).is_empty());
}
