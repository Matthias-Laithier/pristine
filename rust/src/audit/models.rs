use std::fmt;

use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Number, Value};

pub(super) const DUPLICATE_FIELDS: &str = "native JSON has duplicate fields";
pub(super) const NONFINITE_NUMBER: &str = "native JSON has a nonfinite number";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyFinding {
    pub source_path: String,
    pub source_type: String,
    pub package: String,
    pub version: String,
    pub ecosystem: String,
    pub advisory_id: String,
    pub aliases: Vec<String>,
    pub fixed_versions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceEvidence {
    pub path: String,
    pub source_type: String,
    pub package_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditReport {
    pub findings: Vec<DependencyFinding>,
    pub sources: Vec<SourceEvidence>,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditCounts {
    pub advisory_records: usize,
    pub packages: usize,
    pub sources: usize,
    pub verification_failures: usize,
}

pub(super) struct StrictValue(pub(super) Value);
struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = StrictValue;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Bool(value)))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Number(value.into())))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Number(value.into())))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E>
    where
        E: serde::de::Error,
    {
        Number::from_f64(value)
            .map(|number| StrictValue(Value::Number(number)))
            .ok_or_else(|| E::custom(NONFINITE_NUMBER))
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::String(value.to_string())))
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::String(value)))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Null))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(StrictValue(Value::Null))
    }

    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut values = Vec::new();
        while let Some(value) = sequence.next_element::<StrictValue>()? {
            values.push(value.0);
        }
        Ok(StrictValue(Value::Array(values)))
    }

    fn visit_map<A>(self, mut input: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let mut document = Map::new();
        while let Some((key, value)) = input.next_entry::<String, StrictValue>()? {
            if document.contains_key(&key) {
                return Err(serde::de::Error::custom(DUPLICATE_FIELDS));
            }
            document.insert(key, value.0);
        }
        Ok(StrictValue(Value::Object(document)))
    }
}

impl<'de> Deserialize<'de> for StrictValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(StrictVisitor)
    }
}

impl AuditReport {
    pub fn new(findings: Vec<DependencyFinding>, sources: Vec<SourceEvidence>, problems: Vec<String>) -> Self {
        Self {
            findings,
            sources,
            problems,
        }
    }

    pub fn verification_failed(&self) -> bool {
        !self.problems.is_empty() || !self.sources.iter().any(|source| source.package_count > 0)
    }

    pub(super) fn verification_status(&self) -> &'static str {
        if self.verification_failed() {
            "incomplete"
        } else {
            "complete"
        }
    }

    pub fn counts(&self) -> AuditCounts {
        let failed = usize::from(self.verification_failed());
        AuditCounts {
            advisory_records: self.findings.len(),
            packages: self.sources.iter().map(|source| source.package_count).sum(),
            sources: self.sources.len(),
            verification_failures: self.problems.len().max(failed),
        }
    }
}
